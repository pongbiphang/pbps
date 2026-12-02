//! The table expressions a plan introduces, stated over model types (DEC-2798.48).
//!
//! Which changes introduce an expression the engine evaluates over stored rows
//! or binds as code: a CHECK, a DEFAULT, a generated column, an index key or
//! predicate, an exclusion constraint, a policy clause, and the code a domain
//! holds. They are plan facts, read from the change alone, so an engine that
//! binds them and a neutral default that must refuse them ask the same
//! function and cannot disagree about what a plan carries.

use crate::{
    Change, ColumnChange, ColumnType, ConstraintChange, IndexChange, ManagedType, PolicyChange,
    TableChange, TypeChange, TypeRef, TypeValueChange, ValueSource,
};

/// Whether an exclusion constraint holds a key expression or a predicate, the only
/// parts that can call a routine. One that is only columns carries nothing.
fn exclusion_holds_expression(exclusion: &crate::ExclusionConstraint) -> bool {
    exclusion.filter.is_some()
        || exclusion
            .keys
            .iter()
            .any(|k| k.key.key.expression().is_some())
}

/// The change whose expressions are judged for `change`. A rebuild's recipe builds a parent
/// index, key or exclusion with the ordinary statement over the copied rows, so its
/// expressions are those of the ordinary change it stands for (`parent_change`): without
/// this, a recipe's key or predicate would call a routine as the deployer, unjudged. The
/// judgment holds for the binding on the parent's `search_path`, so the recipe's emit runs
/// every statement, a leaf's too, on that path (`build_partitioned_index`); a statement on
/// another path would call what this never judged. Every other change is its own.
pub fn judged(change: &Change) -> std::borrow::Cow<'_, Change> {
    if let Change::Index(IndexChange::BuildPartitionedIndex(recipe)) = change {
        std::borrow::Cow::Owned(recipe.parent_change())
    } else {
        std::borrow::Cow::Borrowed(change)
    }
}

/// Whether `change` introduces an expression that is judged.
#[must_use]
#[allow(
    clippy::wildcard_enum_match_arm,
    reason = "the changes that carry no expression this module judges are every other one"
)]
pub fn carries(change: &Change) -> bool {
    let change = &*judged(change);
    if domain_code(change).is_some() {
        return true;
    }
    match change {
        Change::Table(TableChange::CreateTable { table, .. }) => {
            table.partition_of.is_none()
                && (!table.checks.is_empty()
                    || table.columns.values().any(|c| has_value(&c.value_source)))
        }
        Change::Column(ColumnChange::AddColumn { column, .. }) => has_value(&column.value_source),
        Change::Column(ColumnChange::AlterColumnDefault { to, .. }) => to.is_some(),
        Change::Column(ColumnChange::AlterColumnExpression { .. })
        | Change::Constraint(ConstraintChange::AddCheck { .. }) => true,
        // A key that is only a column, and no filter, calls nothing; such an
        // index is also the one built concurrently, outside any transaction.
        Change::Index(IndexChange::AddIndex { index, .. }) => index.holds_expression(),
        // The same shape as an index: the add evaluates the keys and the predicate over the
        // rows, whether the plan adds the constraint or restores it after a rebuild.
        Change::Constraint(ConstraintChange::SetExclusion { to: Some(x), .. }) => {
            exclusion_holds_expression(x)
        }
        Change::Policy(PolicyChange::CreatePolicy { policy, .. }) => {
            policy.using.is_some() || policy.with_check.is_some()
        }
        _ => false,
    }
}

/// The code a domain gets from `change`, as a domain that holds only it, and
/// the domain's name: its CHECKs and DEFAULT when it is created or rebuilt, and
/// whichever half of an in-place alteration adds them. `None` when there is
/// none (NOT NULL runs no code).
#[allow(
    clippy::wildcard_enum_match_arm,
    reason = "the changes that give a domain no code are every other one"
)]
pub fn domain_code(change: &Change) -> Option<(TypeRef, ManagedType)> {
    let (name, mut domain) = match change {
        Change::Type(TypeChange::CreateType {
            name, definition, ..
        }) => (name, (**definition).clone()),
        Change::TypeValue(TypeValueChange::EnumRebuild {
            name,
            step:
                crate::EnumRebuildStep::Create {
                    definition, over, ..
                },
            ..
        }) => (name, over_the_replacement(definition, over.as_ref())),
        Change::TypeValue(TypeValueChange::AlterDomain {
            name,
            from,
            to,
            half,
            ..
        }) => {
            let delta = crate::DomainDelta::of(from, to)?;
            let mut domain = (**to).clone();
            if let ManagedType::Domain {
                default, checks, ..
            } = &mut domain
            {
                match half {
                    crate::DomainHalf::Loosen => {
                        *default = delta.default.flatten().map(str::to_owned);
                        checks.clear();
                    }
                    crate::DomainHalf::Tighten => {
                        *default = None;
                        *checks = delta
                            .add_checks
                            .iter()
                            .map(|(n, t)| ((*n).clone(), (*t).to_owned()))
                            .collect();
                    }
                }
            }
            (name, domain)
        }
        _ => return None,
    };
    let ManagedType::Domain {
        not_null,
        default,
        checks,
        ..
    } = &mut domain
    else {
        return None;
    };
    *not_null = false;
    (default.is_some() || !checks.is_empty()).then(|| (name.clone(), domain))
}

/// A domain's definition with its base replaced by the replacement of the base
/// it is built over, while that is rebuilt too (DEC-1635.9).
pub fn over_the_replacement(
    definition: &crate::ManagedType,
    over: Option<&crate::TypeRef>,
) -> crate::ManagedType {
    let mut effective = definition.clone();
    if let (Some(over), crate::ManagedType::Domain { base, .. }) = (over, &mut effective) {
        let replacement = ColumnType::reference(over.clone());
        *base = if base.is_array() {
            replacement.into_array()
        } else {
            replacement
        };
    }
    effective
}

fn has_value(source: &ValueSource) -> bool {
    matches!(source, ValueSource::Default(_) | ValueSource::Generated(_))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Column, ExclusionConstraint, ExclusionKey, ExclusionTiming, IndexColumn, IndexMethod,
        OperatorRef, Table, TableName, Uid, UidKind,
    };

    fn exclusion(key: IndexColumn, filter: Option<&str>) -> Box<ExclusionConstraint> {
        Box::new(ExclusionConstraint {
            method: IndexMethod::Btree,
            keys: vec![ExclusionKey {
                key,
                operator: OperatorRef::symbol("=").unwrap(),
            }],
            include: Vec::new(),
            storage_parameters: Default::default(),
            filter: filter.map(str::to_owned),
            timing: ExclusionTiming::Immediate,
        })
    }

    fn set_exclusion(to: Option<Box<ExclusionConstraint>>) -> Change {
        Change::Constraint(ConstraintChange::SetExclusion {
            table: TableName::new("app", "t"),
            name: "x".into(),
            from: None,
            to,
            rehearsal: None,
        })
    }

    fn uid() -> Uid {
        Uid::derived(UidKind::Column, "app.t.a", 0)
    }

    fn column_with(source: ValueSource) -> Column {
        let mut column = Column::new("integer".parse().unwrap());
        column.value_source = source;
        column
    }

    #[test]
    fn a_default_a_check_or_a_generated_column_introduces_an_expression() {
        let add = |source| {
            Change::Column(ColumnChange::AddColumn {
                uid: uid(),
                table: TableName::new("app", "t"),
                name: "a".into(),
                column: Box::new(column_with(source)),
            })
        };
        assert!(carries(&add(ValueSource::Default("1".into()))));
        // Negative: no value, or one that is not code.
        assert!(!carries(&add(ValueSource::None)));
        let alter = |to: Option<&str>| {
            Change::Column(ColumnChange::AlterColumnDefault {
                uid: uid(),
                column: TableName::new("app", "t").column("a"),
                from: None,
                to: to.map(str::to_owned),
            })
        };
        assert!(carries(&alter(Some("1"))));
        assert!(!carries(&alter(None)));
        let mut table = Table::default();
        table
            .columns
            .insert("a".into(), column_with(ValueSource::None));
        let create = |table: Table| {
            Change::Table(crate::TableChange::CreateTable {
                uid: Uid::derived(UidKind::Table, "app.t", 0),
                name: TableName::new("app", "t"),
                table: Box::new(table),
                beside_default: None,
                moves_at_most: None,
            })
        };
        assert!(!carries(&create(table.clone())));
        table
            .columns
            .insert("b".into(), column_with(ValueSource::Default("2".into())));
        assert!(carries(&create(table)));
    }

    #[test]
    fn an_exclusion_carries_expressions_only_when_its_add_holds_one() {
        let columns = exclusion(IndexColumn::column("a"), None);
        assert!(!carries(&set_exclusion(Some(columns.clone()))));
        assert!(carries(&set_exclusion(Some(exclusion(
            IndexColumn::column("a"),
            Some("a > 0")
        )))));
        // Negative: the drop half evaluates nothing.
        assert!(!carries(&set_exclusion(None)));
        assert!(!exclusion_holds_expression(&columns));
    }

    #[test]
    fn a_check_a_generated_expression_or_a_policy_predicate_introduces_an_expression() {
        let table = TableName::new("app", "t");
        let add_check = Change::Constraint(ConstraintChange::AddCheck {
            table: table.clone(),
            name: "ck".into(),
            constraint: crate::CheckConstraint {
                expression: "a > 0".into(),
            },
        });
        assert!(carries(&add_check));
        let alter_expression = Change::Column(ColumnChange::AlterColumnExpression {
            uid: uid(),
            column: table.column("a"),
            from: "a + 1".into(),
            to: "a + 2".into(),
        });
        assert!(carries(&alter_expression));
        let policy = |using: Option<&str>, with_check: Option<&str>| {
            Change::Policy(PolicyChange::CreatePolicy {
                table: table.clone(),
                name: "p".into(),
                policy: crate::RowPolicy {
                    using: using.map(Into::into),
                    with_check: with_check.map(Into::into),
                    ..Default::default()
                },
                origin: crate::RowSecurityOrigin::Created,
            })
        };
        assert!(carries(&policy(Some("true"), None)));
        assert!(carries(&policy(None, Some("true"))));
        // Negative: a policy with neither predicate calls nothing.
        assert!(!carries(&policy(None, None)));
        // A created table carries one through its checks, not through a column
        // without a value, and a partition of another table through neither.
        let mut with_check = Table::default();
        with_check.checks.insert(
            "ck".into(),
            crate::CheckConstraint {
                expression: "true".into(),
            },
        );
        let create = |table: Table| {
            Change::Table(crate::TableChange::CreateTable {
                uid: Uid::derived(UidKind::Table, "app.t", 0),
                name: TableName::new("app", "t"),
                table: Box::new(table),
                beside_default: None,
                moves_at_most: None,
            })
        };
        assert!(carries(&create(with_check.clone())));
        with_check.partition_of = Some(crate::PartitionOf {
            parent: "app.p".parse().unwrap(),
            bound: crate::PartitionBound::Range {
                from: vec![crate::BoundDatum::Value("1".into())],
                to: vec![crate::BoundDatum::Value("2".into())],
            },
            columns: Default::default(),
        });
        assert!(!carries(&create(with_check)));
    }

    #[test]
    fn a_change_that_is_not_a_recipe_is_judged_as_itself() {
        let change = set_exclusion(Some(exclusion(IndexColumn::column("a"), None)));
        assert!(matches!(judged(&change), std::borrow::Cow::Borrowed(_)));
    }
}
