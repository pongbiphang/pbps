//! Dependency-bearing parts of a change, before any consumer chooses its policy.
//!
//! A removed binding, a rewritten declaration and an owner taking its parts away
//! are different facts. In particular, a partition can lose its own default and
//! still receive its parent's expression. Preserve that transition rather than
//! making each consumer recover it from `Change` (DEC-1773.1).

use crate::ColumnChange;
use crate::ConstraintChange;
use crate::GrantChange;
use crate::IndexChange;
use crate::ModuleChange;
use crate::PartitionChange;
use crate::PolicyChange;
use crate::TableChange;
use crate::TypeChange;
use crate::TypeValueChange;
use crate::{Change, ColumnField, ColumnRef, ModuleId, ModuleKind, TableName, ValueSource};

/// Where a part's creation comes from. A table's inline default is not a separate
/// restoration step that can be woven around a routine replacement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    Direct,
    Contained,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Effect {
    Created,
    Removed,
    Rewritten,
    Renamed,
    Redefined(ColumnField),
}

/// The declaration transition, not an assertion about the prior catalog row.
/// `Partition { from: None, .. }` can still replace an inherited expression.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DefaultChange<'a> {
    Declaration,
    Column {
        from: Option<&'a str>,
        to: Option<&'a str>,
    },
    Partition {
        from: Option<&'a str>,
        to: Option<&'a str>,
        fallback: Option<&'a str>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Part<'a> {
    Table(&'a TableName),
    Column(ColumnRef),
    Default {
        column: ColumnRef,
        change: DefaultChange<'a>,
    },
    Generated(ColumnRef),
    Named {
        table: &'a TableName,
        kind: crate::Part,
        // Policy names share this borrowed dependency carrier; keep the
        // generic view raw without widening the index/constraint type scope.
        name: &'a str,
    },
    PrimaryKey(&'a TableName),
    Module {
        id: &'a ModuleId,
        kind: ModuleKind,
    },
    /// A check of a domain, by name: what a module the check calls needs
    /// taken off before its drop and put back after its create (#2563
    /// slice 3).
    DomainCheck {
        domain: &'a crate::TypeRef,
        name: &'a str,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PartEffect<'a> {
    pub part: Part<'a>,
    pub effect: Effect,
    pub origin: Origin,
}

fn direct(part: Part<'_>, effect: Effect) -> PartEffect<'_> {
    PartEffect {
        part,
        effect,
        origin: Origin::Direct,
    }
}

/// A domain's checks, by name and text; none for an enum.
fn domain_checks(definition: &crate::ManagedType) -> impl Iterator<Item = (&str, &str)> {
    let checks = match definition {
        crate::ManagedType::Domain { checks, .. } => Some(checks),
        crate::ManagedType::Enum { .. } => None,
    };
    checks
        .into_iter()
        .flatten()
        .map(|(name, text)| (name.raw(), text.as_str()))
}

fn transition(from: bool, to: bool) -> Effect {
    match (from, to) {
        (_, false) => Effect::Removed,
        (false, true) => Effect::Created,
        (true, true) => Effect::Rewritten,
    }
}

impl Change {
    /// Dependency-part facts, with no consumer's removal/rebinding policy.
    ///
    /// This match is exhaustive: a new Change kind cannot compile until its
    /// dependency-part effects have been classified. Existing column-field
    /// facts come from `columns_redefined`, not a second field inventory.
    pub fn part_effects(&self) -> Vec<PartEffect<'_>> {
        let named =
            |table, kind, name, effect| vec![direct(Part::Named { table, kind, name }, effect)];
        let mut out = match self {
            Change::Index(IndexChange::BuildPartitionedIndex(r)) => vec![direct(
                match &r.definition {
                    crate::PartitionIndexDefinition::PrimaryKey(_) => Part::PrimaryKey(&r.parent.name),
                    crate::PartitionIndexDefinition::Index(_) => Part::Named {
                        table: &r.parent.name,
                        kind: crate::Part::Index,
                        name: r.name.raw(),
                    },
                    crate::PartitionIndexDefinition::Unique(_) => Part::Named {
                        table: &r.parent.name,
                        kind: crate::Part::Unique,
                        name: r.name.raw(),
                    },
                    crate::PartitionIndexDefinition::Exclusion(_) => Part::Named {
                        table: &r.parent.name,
                        kind: crate::Part::Exclusion,
                        name: r.name.raw(),
                    },
                },
                Effect::Created,
            )],
Change::Partition(PartitionChange::RebuildPartitionedTable(_)) | Change::Partition(PartitionChange::CopyTableRows(_)) | Change::Partition(PartitionChange::AnalyzeTableTree(_)) => Vec::new(),
            // No dependency part moves but those the rebuild's parts name.
            Change::Table(TableChange::RebuildTable { .. })
            // Its columns' new types are appended below.
            | Change::Table(TableChange::EditStoredTypes { .. }) => Vec::new(),
            Change::Table(TableChange::CreateTable { name, table, .. }) => {
                let mut parts = vec![direct(Part::Table(name), Effect::Created)];
                let mut contained = |part| {
                    parts.push(PartEffect {
                        part,
                        effect: Effect::Created,
                        origin: Origin::Contained,
                    });
                };
                for column in table.columns.keys() {
                    contained(Part::Column(name.column(column)));
                }
                for column in table.expression_columns() {
                    if table
                        .columns
                        .get(column)
                        .is_some_and(|c| matches!(c.value_source, ValueSource::Generated(_)))
                    {
                        contained(Part::Generated(name.column(column)));
                    } else {
                        contained(Part::Default {
                            column: name.column(column),
                            change: DefaultChange::Declaration,
                        });
                    }
                }
                for column in table.computed.keys() {
                    contained(Part::Column(name.column(column)));
                    contained(Part::Generated(name.column(column)));
                }
                parts
            }
            Change::Table(TableChange::DropTable { name, .. }) => vec![direct(Part::Table(name), Effect::Removed)],
            Change::Table(TableChange::RenameTable { from, .. }) => vec![direct(Part::Table(from), Effect::Renamed)],
            Change::Column(ColumnChange::AddColumn {
                table,
                name,
                column,
                ..
            }) => {
                let address = table.column(name);
                let mut parts = vec![direct(Part::Column(address.clone()), Effect::Created)];
                let expression = match column.value_source {
                    ValueSource::Default(_) => Some(Part::Default {
                        column: address,
                        change: DefaultChange::Declaration,
                    }),
                    ValueSource::Generated(_) => Some(Part::Generated(address)),
                    ValueSource::None | ValueSource::Identity(_) | ValueSource::Sequence(_) => None,
                };
                if let Some(part) = expression {
                    parts.push(PartEffect {
                        part,
                        effect: Effect::Created,
                        origin: Origin::Contained,
                    });
                }
                parts
            }
            Change::Column(ColumnChange::AddComputedColumn { table, name, .. }) => vec![
                direct(Part::Column(table.column(name)), Effect::Created),
                PartEffect { part: Part::Generated(table.column(name)), effect: Effect::Created, origin: Origin::Contained },
            ],
            Change::Column(ColumnChange::DropComputedColumn { table, name, .. }) => vec![
                direct(Part::Column(table.column(name)), Effect::Removed),
                PartEffect { part: Part::Generated(table.column(name)), effect: Effect::Removed, origin: Origin::Contained },
            ],
            Change::Column(ColumnChange::DropColumn { column, .. }) => {
                vec![direct(Part::Column(column.clone()), Effect::Removed)]
            }
            Change::Column(ColumnChange::RenameColumn { table, from, .. }) => {
                vec![direct(Part::Column(table.column(from)), Effect::Renamed)]
            }
            Change::Column(ColumnChange::AlterColumnDefault {
                column, from, to, ..
            }) => vec![direct(
                Part::Default {
                    column: column.clone(),
                    change: DefaultChange::Column {
                        from: from.as_deref(),
                        to: to.as_deref(),
                    },
                },
                transition(from.is_some(), to.is_some()),
            )],
            Change::Partition(PartitionChange::SetPartitionDefault {
                table,
                column,
                from,
                to,
                fallback,
                ..
            }) => vec![direct(
                Part::Default {
                    column: table.column(column),
                    change: DefaultChange::Partition {
                        from: from.as_deref(),
                        to: to.as_deref(),
                        fallback: fallback.as_deref(),
                    },
                },
                transition(from.is_some(), to.is_some() || fallback.is_some()),
            )],
            Change::Column(ColumnChange::AlterColumnExpression { column, .. }) => {
                vec![direct(Part::Generated(column.clone()), Effect::Rewritten)]
            }
            Change::Policy(PolicyChange::DropPolicy { table, name, .. }) => {
                named(table, crate::Part::Policy, name, Effect::Removed)
            }
            Change::Policy(PolicyChange::CreatePolicy { table, name, .. }) => {
                named(table, crate::Part::Policy, name, Effect::Created)
            }
            Change::Constraint(ConstraintChange::AddCheck { table, name, .. }) => {
                named(table, crate::Part::Check, name.raw(), Effect::Created)
            }
            Change::Constraint(ConstraintChange::DropCheck { table, name }) => {
                named(table, crate::Part::Check, name.raw(), Effect::Removed)
            }
            Change::Index(IndexChange::AddIndex { table, name, .. }) => {
                named(table, crate::Part::Index, name.raw(), Effect::Created)
            }
            Change::Index(IndexChange::DropIndex { table, name }) => {
                named(table, crate::Part::Index, name.raw(), Effect::Removed)
            }
            Change::Constraint(ConstraintChange::AddUnique { table, name, .. }) => {
                named(table, crate::Part::Unique, name.raw(), Effect::Created)
            }
            Change::Constraint(ConstraintChange::DropUnique { table, name }) => {
                named(table, crate::Part::Unique, name.raw(), Effect::Removed)
            }
            Change::Constraint(ConstraintChange::SetExclusion {
                table, name, to, ..
            }) => named(
                table,
                crate::Part::Exclusion,
                name.raw(),
                if to.is_some() {
                    Effect::Created
                } else {
                    Effect::Removed
                },
            ),
            Change::Constraint(ConstraintChange::AddForeignKey { table, name, .. }) => {
                named(table, crate::Part::ForeignKey, name.raw(), Effect::Created)
            }
            Change::Constraint(ConstraintChange::DropForeignKey { table, name }) => {
                named(table, crate::Part::ForeignKey, name.raw(), Effect::Removed)
            }
            Change::Constraint(ConstraintChange::SetPrimaryKey {
                table, from, to, ..
            }) => {
                // No prior key and no replacement is not a catalog removal.
                if from.is_none() && to.is_none() {
                    Vec::new()
                } else {
                    vec![direct(
                        Part::PrimaryKey(table),
                        transition(from.is_some(), to.is_some()),
                    )]
                }
            }
            Change::Module(ModuleChange::CreateModule { id, module }) => vec![direct(
                Part::Module {
                    id,
                    kind: module.kind,
                },
                Effect::Created,
            )],
            Change::Module(ModuleChange::AlterModule { id, module, .. }) => vec![direct(
                Part::Module {
                    id,
                    kind: module.kind,
                },
                Effect::Rewritten,
            )],
            Change::Module(ModuleChange::DropModule { id, kind }) => {
                vec![direct(Part::Module { id, kind: *kind }, Effect::Removed)]
            }
            // Loosening drops the checks the new definition removed or
            // changed; tightening adds the ones it added or changed
            // (DEC-1635.8). A domain's drop and create take all of them.
            Change::TypeValue(TypeValueChange::AlterDomain {
                name, from, to, half, ..
            }) => {
                // The emitter's own delta, keyed, so the effects and the SQL
                // agree on which check is changed (#3383 review).
                let Some(delta) = crate::DomainDelta::of(from, to) else {
                    return Vec::new();
                };
                let (checks, effect): (Vec<_>, _) = match half {
                    crate::DomainHalf::Loosen => (delta.drop_checks, Effect::Removed),
                    crate::DomainHalf::Tighten => (
                        delta.add_checks.into_iter().map(|(check, _)| check).collect(),
                        Effect::Created,
                    ),
                };
                checks
                    .into_iter()
                    .map(|check| {
                        direct(
                            Part::DomainCheck {
                                domain: name,
                                name: check.raw(),
                            },
                            effect,
                        )
                    })
                    .collect()
            }
            Change::Type(TypeChange::DropType { name, definition, .. }) => domain_checks(definition)
                .map(|(check, _)| direct(Part::DomainCheck { domain: name, name: check }, Effect::Removed))
                .collect(),
            Change::Type(TypeChange::CreateType { name, definition, .. }) => domain_checks(definition)
                .map(|(check, _)| direct(Part::DomainCheck { domain: name, name: check }, Effect::Created))
                .collect(),
            // These kinds have no separate dependency-bearing definition in
            // this projection. Column field changes are appended below.
            Change::Partition(PartitionChange::DetachPartition { .. })
            | Change::Partition(PartitionChange::AttachPartition { .. })
            | Change::Column(ColumnChange::AlterColumnType { .. })
            | Change::Column(ColumnChange::AlterColumnNullability { .. })
            // A numbering source's sequence is no part this projection
            // names; PostgreSQL's drop impact finds it by its dependency on
            // the column (#1889).
            | Change::Column(ColumnChange::AlterColumnNumbering { .. })
            | Change::Column(ColumnChange::SetColumnDeprecated { .. })
            | Change::Policy(PolicyChange::SetRowSecurity { .. })
            | Change::TableProperty(_)
            | Change::Partition(PartitionChange::SetPartitionNotNull { .. })
            | Change::Index(IndexChange::SetIndexStorageParameters { .. })
            | Change::Row(_)
            | Change::TypeValue(
                TypeValueChange::AddEnumValue { .. }
                | TypeValueChange::RenameEnumValue { .. }
                | TypeValueChange::EnumRebuild { .. },
            )
            | Change::Type(TypeChange::RenameType { .. })
             | Change::Role(_) | Change::Search(_) | Change::Extension(_) | Change::Permission(GrantChange::Grant { .. }) | Change::Permission(GrantChange::Revoke { .. }) | Change::Permission(GrantChange::PublicExecution { .. }) => Vec::new(),
        };
        out.extend(
            self.columns_redefined()
                .into_iter()
                .map(|(column, field)| direct(Part::Column(column), Effect::Redefined(field))),
        );
        out
    }
}
