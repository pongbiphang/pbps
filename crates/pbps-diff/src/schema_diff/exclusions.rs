//! Exclusion constraints: their diff, the hazards a change carries, and when one adopts another.

use super::constraints::may_share_key;
use super::*;

/// Whether `key` is held by `exclusion` as a plain column key excluded with
/// `=`: what PostgreSQL 18 requires of each partition-key column of a
/// partitioned table's exclusion (DEC-2448.6). An `INCLUDE` column, a cast and
/// an expression over the column do not hold it (measured on 18.6).
pub fn holds_key_with_equality(
    exclusion: &pbps_model::ExclusionConstraint,
    key: &ColumnName,
) -> bool {
    exclusion
        .keys
        .iter()
        .any(|k| k.key.key.column() == Some(key) && k.operator.as_symbol() == "=")
}

/// Whether a parent's exclusion might take a partition's own as its clone, by
/// a comparison looser than the engine's, as [`may_adopt`] is for an index
/// (#1671, DEC-1671.1): the number of keys, and at each position the same
/// column ([`may_share_key`]). Operators, method, predicate and `INCLUDE` are
/// left out. The engine's exact rule (method, keys with classes and operators,
/// `INCLUDE` and predicate; DEC-2448.6, DEC-2961.1) is asked nowhere: a plan
/// builds an own after the parent's, so nothing is refused by it (DEC-3108.1).
pub fn may_adopt_exclusion(
    parent: &pbps_model::ExclusionConstraint,
    own: &pbps_model::ExclusionConstraint,
    dialect: &(impl Dialect + ?Sized),
) -> bool {
    parent.keys.len() == own.keys.len()
        && parent
            .keys
            .iter()
            .zip(&own.keys)
            .all(|(p, o)| may_share_key(&p.key.key, &o.key.key, dialect))
}

/// A table's exclusion constraints, by name (DEC-2448.3, DEC-2448.4).
///
/// - **Added**: a change of its own.
/// - **Options only** (storage parameters): `ALTER INDEX .. SET/RESET` on the
///   backing index, the constraint standing (measured on 16.15 and 18.6), as an
///   index's are, under the method's per-parameter verdicts.
/// - **Any other difference at one name**: a replacement, as two changes (the
///   old one's drop and the new one's add) so each takes the ordering class its
///   direction needs. It needs no reason: the name keeps its logical member,
///   and the plan states the drop and the validation.
/// - **Gone from the declaration** (which a rename is, with an add beside it):
///   a drop, and it needs the retirement a human recorded for *this*
///   definition, else it is refused with the command that records it. The
///   table's own drop never gets here: its intent covers its parts.
pub(super) fn diff_exclusions(
    name: &TableName,
    base: &Table,
    declared: &Table,
    retired: &dyn Fn(&pbps_model::ObjectLocalName) -> bool,
    changes: &mut Vec<Change>,
    errs: &mut Vec<DiffError>,
) {
    let drop_half = |key: &pbps_model::ObjectLocalName, was: &pbps_model::ExclusionConstraint| {
        Change::Constraint(ConstraintChange::SetExclusion {
            table: name.clone(),
            name: key.clone(),
            from: Some(Box::new(was.clone())),
            to: None,
            rehearsal: None,
        })
    };
    let add_half = |key: &pbps_model::ObjectLocalName, now: &pbps_model::ExclusionConstraint| {
        Change::Constraint(ConstraintChange::SetExclusion {
            table: name.clone(),
            name: key.clone(),
            from: None,
            to: Some(Box::new(now.clone())),
            rehearsal: None,
        })
    };
    for (key, was) in &base.exclude {
        match declared.exclude.get(key) {
            Some(now) if now == was => {}
            Some(now) => {
                let bare = |x: &pbps_model::ExclusionConstraint| {
                    let mut x = x.clone();
                    x.storage_parameters.clear();
                    x
                };
                let edit = (bare(was) == bare(now)).then(|| {
                    parameter_edit(
                        was.method.policy(),
                        &was.storage_parameters,
                        &now.storage_parameters,
                    )
                });
                match edit {
                    // A partitioned parent's index takes no `ALTER INDEX SET`/`RESET`
                    // (42809, measured on 18.6 for its exclusion's index): the edit is a
                    // replacement, whose add carries the final options (DEC-2449.1).
                    Some(ParameterEdit::Alter { .. }) if declared.partition_by.is_some() => {
                        changes.push(drop_half(key, was));
                        changes.push(add_half(key, now));
                    }
                    Some(ParameterEdit::Alter { set, reset }) => {
                        changes.push(Change::Index(IndexChange::SetIndexStorageParameters {
                            table: name.clone(),
                            target: IndexPart::Exclusion(key.clone()),
                            method: was.method,
                            set,
                            reset,
                        }));
                    }
                    Some(ParameterEdit::Refuse { parameter }) => {
                        errs.push(DiffError::IndexParameterRefused {
                            table: name.clone(),
                            target: format!("exclusion constraint {}", key.shown()),
                            method: was.method.as_str(),
                            parameter,
                        });
                    }
                    Some(ParameterEdit::Unchanged) | Some(ParameterEdit::Rebuild) | None => {
                        changes.push(drop_half(key, was));
                        changes.push(add_half(key, now));
                    }
                }
            }
            None if retired(key) => changes.push(drop_half(key, was)),
            None => errs.push(DiffError::ExclusionRefused {
                table: name.clone(),
                name: key.clone(),
                reason: format!(
                    "dropping it (a rename is a drop and an add) needs a recorded reason: run \
                     `pbps drop-exclusion {} {} --reason \"..\"` and commit the identity file \
                     (`--since REV` names the revision that still declares it, if the \
                     declarations that dropped it are committed already)",
                    name.shown(),
                    key.shown()
                ),
            }),
        }
    }
    for (key, now) in &declared.exclude {
        if !base.exclude.contains_key(key) {
            changes.push(add_half(key, now));
        }
    }
}

/// A column change under a standing object that holds it (DEC-2448.3, DEC-2448.4,
/// DEC-2448.5, DEC-3272.1).
///
/// - A **drop** is refused by name where an index, a check or an exclusion
///   constraint of the table holds the column and the same plan does not drop or
///   replace it ([`refuse_holders_of_dropped_column`]). The engine would drop the
///   object with the column in no statement of the plan, or refuse the column
///   drop (measured on 16.15 and 18.6), and an expression or a predicate is not
///   parsed, so the declarations can still hold it.
/// - A **retype** or an **expression** change under an exclusion constraint the
///   plan does not already drop or replace is stated. The engine silently
///   rebuilds it, under an exclusive lock, when a column is retyped or a
///   generated one has its expression set (measured on 16.15 and 18.6): a
///   rebuild no plan states. The constraint's drop and its add of the declared
///   definition are two changes beside it, as a replacement's are, in the
///   classes that put the drop before the column change and the add after it. A
///   conflicting rebuild then fails as one transaction with the old constraint
///   standing, and the plan shows the `destructive` and `constraint` risks the
///   engine would have taken unseen. The definition is declared, because a
///   differing one is a replacement already.
///
/// A key that is an expression, a predicate or a check, names its columns in
/// text this model does not parse, so a column its text mentions counts as one it
/// holds.
///
/// `before` is the table as the base holds it, which a drop is asked of: the
/// column dropped is the base's, and a plan that renames another column into its
/// name (DEC-474) has not moved an object over the one that stays. `renamed` is
/// the same with the plan's column renames applied, which a retype is asked of:
/// the retyped column is named as the declarations name it.
pub(super) fn column_hazards<'a>(
    name: &TableName,
    before: &Table,
    renamed: &Table,
    declared: Option<&Table>,
    changes: impl IntoIterator<Item = &'a Change>,
    dialect: &(impl Dialect + ?Sized),
    errs: &mut Vec<DiffError>,
) -> Vec<Change> {
    let mut stated = Vec::new();
    let changes: Vec<&Change> = changes.into_iter().collect();
    let handled = |key: &pbps_model::ObjectLocalName| {
        changes.iter().any(|c| {
            matches!(c, Change::Constraint(ConstraintChange::SetExclusion { table, name: n, .. })
                if table == name && n == key)
        })
    };
    let released = Released::of(name, changes.iter().copied());
    for change in changes.iter().copied() {
        if let Change::Column(ColumnChange::DropColumn { column, .. }) = change {
            refuse_holders_of_dropped_column(
                name,
                before,
                &column.name,
                &released,
                dialect,
                |object, remedy| {
                    format!(
                        "column `{}` is dropped while the {object} holds it: the engine would \
                         drop the {object} with the column in no statement of the plan, or \
                         refuse the column drop; {remedy} in the same plan, or keep the column",
                        column.name.shown()
                    )
                },
                errs,
            );
            continue;
        }
        let Some(column) = retyped_column(change) else {
            continue;
        };
        for (key, x) in &renamed.exclude {
            if exclusion_names(x, &column.name, dialect)
                && !handled(key)
                && !stated.iter().any(|s| exclusion_change_of(s, name, key))
            {
                // Gone from the declarations is the retirement gate's refusal, not
                // this one's; a definition that differs is a replacement, and
                // `handled` has seen it.
                if let Some(now) = declared.and_then(|t| t.exclude.get(key)) {
                    stated.push(Change::Constraint(ConstraintChange::SetExclusion {
                        table: name.clone(),
                        name: key.clone(),
                        from: Some(Box::new(x.clone())),
                        to: None,
                        rehearsal: None,
                    }));
                    stated.push(Change::Constraint(ConstraintChange::SetExclusion {
                        table: name.clone(),
                        name: key.clone(),
                        from: None,
                        to: Some(Box::new(now.clone())),
                        rehearsal: None,
                    }));
                }
            }
        }
    }
    stated
}

/// A rebuild writes kept checks and predicates again from their declared text,
/// and only the engine knows what a word of it names once the table's columns
/// have other names. So the text is not read: where the plan renames a column of
/// the table, or adds one under a name of the rowid, each kept check, and each
/// kept index that has a predicate or a key that is not a column, is refused
/// (DEC-2950.40).
pub(super) fn refuse_texts_a_rebuild_would_rebind(
    name: &TableName,
    before: &Table,
    changes: &[&Change],
    dialect: &(impl Dialect + ?Sized),
    errs: &mut Vec<DiffError>,
) {
    enum Why<'a> {
        Renamed(&'a ColumnName, &'a ColumnName),
        Rowid(&'a ColumnName),
    }
    let renamed = changes.iter().find_map(|change| {
        if let Change::Column(ColumnChange::RenameColumn { from, to, .. }) = change
            && dialect.fold_ident(from.raw()) != dialect.fold_ident(to.raw())
        {
            Some(Why::Renamed(from, to))
        } else {
            None
        }
    });
    let added = || {
        changes.iter().find_map(|change| {
            if let Change::Column(ColumnChange::AddColumn { name, .. }) = change
                && dialect.names_the_rowid(name)
            {
                Some(Why::Rowid(name))
            } else {
                None
            }
        })
    };
    let Some(why) = renamed.or_else(added) else {
        return;
    };
    let reason = |object: &str| match why {
        Why::Renamed(from, to) => format!(
            "column `{}` is renamed to `{}` in the plan that rebuilds its table, and the rebuild \
             would write the {object} again from its declared text, which may be read \
             differently once the column has its new name; rename the column in a plan of its \
             own first, writing the text as the rename leaves it, then make the change that \
             needs the rebuild (#3540)",
            from.shown(),
            to.shown()
        ),
        Why::Rowid(column) => format!(
            "column `{}` is added under a name of the rowid, which only a rebuild can do, and \
             the rebuild would write the {object} again from its declared text, where a word \
             that reads the rowid by that name would read the new column instead; give the \
             column another name, or change the {object}'s text in the same plan (#3540)",
            column.shown()
        ),
    };
    let released = Released::of(name, changes.iter().copied());
    for key in before.checks.keys() {
        if !released.checks.contains(key) {
            let (table, name, reason) = (name.clone(), key.clone(), reason("check"));
            errs.push(DiffError::CheckRefused {
                table,
                name,
                reason,
            });
        }
    }
    for (key, index) in &before.indexes {
        let text = index.filter.is_some() || index.columns.iter().any(|c| c.key.column().is_none());
        if text && !released.indexes.contains(key) {
            let (table, name, reason) = (name.clone(), key.clone(), reason("index"));
            errs.push(DiffError::IndexRefused {
                table,
                name,
                reason,
            });
        }
    }
}

/// The objects of one table that a plan's changes drop, by kind: a pure drop and
/// a replacement's drop half alike. Built once from the table's changes, so each
/// holder of each dropped column is a lookup and not another search of the list
/// (DEC-3272.1). A name is of one kind only: an index and a check of one name
/// release nothing of each other.
#[derive(Default)]
pub(crate) struct Released<'a> {
    pub(super) exclusions: BTreeSet<&'a pbps_model::ObjectLocalName>,
    pub(super) indexes: BTreeSet<&'a pbps_model::ObjectLocalName>,
    pub(super) checks: BTreeSet<&'a pbps_model::ObjectLocalName>,
}

impl<'a> Released<'a> {
    /// What `changes` drop of `table`; a change to another table releases nothing.
    #[allow(clippy::wildcard_enum_match_arm)]
    pub(crate) fn of(table: &TableName, changes: impl IntoIterator<Item = &'a Change>) -> Self {
        let mut released = Self::default();
        for change in changes {
            match change {
                Change::Constraint(ConstraintChange::SetExclusion {
                    table: t,
                    name,
                    to: None,
                    ..
                }) if t == table => {
                    released.exclusions.insert(name);
                }
                Change::Index(IndexChange::DropIndex { table: t, name }) if t == table => {
                    released.indexes.insert(name);
                }
                Change::Constraint(ConstraintChange::DropCheck { table: t, name })
                    if t == table =>
                {
                    released.checks.insert(name);
                }
                _ => {}
            }
        }
        released
    }
}

/// Every exclusion constraint, index and check of `table` that holds `column`,
/// refused by name unless `released` drops it, which a replacement does
/// too (DEC-2990.1, DEC-3272.1). `table` is the definition before the plan, and
/// `name` is what the plan's changes to it call it. `reason` is given the
/// object's noun and the remedy that fits it.
///
/// One list for every kind of object, so a kind the engine takes with a column
/// is not met in one caller and missed in the other: the table's own, and a
/// partition's under its parent's drop (`refuse_own_parts`).
pub(crate) fn refuse_holders_of_dropped_column(
    name: &TableName,
    table: &Table,
    column: &ColumnName,
    released: &Released<'_>,
    dialect: &(impl Dialect + ?Sized),
    reason: impl Fn(&str, &str) -> String,
    errs: &mut Vec<DiffError>,
) {
    for (key, x) in &table.exclude {
        if !released.exclusions.contains(key) && exclusion_names(x, column, dialect) {
            errs.push(DiffError::ExclusionRefused {
                table: name.clone(),
                name: key.clone(),
                reason: reason(
                    "constraint",
                    "drop it (`pbps drop-exclusion`) or replace it",
                ),
            });
        }
    }
    for (key, index) in &table.indexes {
        if !released.indexes.contains(key)
            && holds_column(
                index.columns.iter().map(|c| &c.key),
                &index.include,
                index.filter.as_deref(),
                column,
                dialect,
            )
        {
            errs.push(DiffError::IndexRefused {
                table: name.clone(),
                name: key.clone(),
                reason: reason("index", "drop or replace it"),
            });
        }
    }
    for (key, check) in &table.checks {
        if !released.checks.contains(key)
            && dialect.generation_may_read_column(&check.expression, column)
        {
            errs.push(DiffError::CheckRefused {
                table: name.clone(),
                name: key.clone(),
                reason: reason("check", "drop or replace it"),
            });
        }
    }
}

/// The column a change retypes or sets the expression of, which the engine
/// rebuilds an exclusion over. Public for the connected check of what a managed
/// read leaves out, which [`column_hazards`] cannot see (DEC-3286.1).
#[allow(clippy::wildcard_enum_match_arm)]
pub fn retyped_column(change: &Change) -> Option<&ColumnRef> {
    match change {
        Change::Column(ColumnChange::AlterColumnType { column, .. })
        | Change::Column(ColumnChange::AlterColumnExpression { column, .. }) => Some(column),
        Change::TypeValue(TypeValueChange::EnumRebuild {
            step: pbps_model::EnumRebuildStep::Retype { column, .. },
            ..
        }) => Some(column),
        _ => None,
    }
}

/// The tables whose kept objects the plan has anything to ask of, each with all
/// of its changes: those of `standing` (declared name to base name) that the
/// plan drops, retypes or renames a column of, or adds one to under a name of
/// the rowid. Gathered in one pass over the list, so a plan with none asks no
/// table and costs one scan.
pub(super) fn asked_tables<'a>(
    changes: &'a [Change],
    standing: &BTreeMap<TableName, TableName>,
    dialect: &(impl Dialect + ?Sized),
) -> BTreeMap<&'a TableName, Vec<&'a Change>> {
    let asks = |c: &Change| {
        use ColumnChange::{AddColumn, DropColumn, RenameColumn};
        matches!(c, Change::Column(DropColumn { .. } | RenameColumn { .. }))
            || matches!(c, Change::Column(AddColumn { name, .. }) if dialect.names_the_rowid(name))
            || retyped_column(c).is_some()
    };
    let asked: BTreeSet<&TableName> = changes
        .iter()
        .filter(|c| asks(c))
        .filter_map(Change::table)
        .filter(|t| standing.contains_key(*t))
        .collect();
    let mut own: BTreeMap<&TableName, Vec<&Change>> = BTreeMap::new();
    if !asked.is_empty() {
        for c in changes {
            if let Some(t) = c.table().filter(|t| asked.contains(t)) {
                own.entry(t).or_default().push(c);
            }
        }
    }
    own
}

fn exclusion_change_of(
    change: &Change,
    table: &TableName,
    key: &pbps_model::ObjectLocalName,
) -> bool {
    matches!(change, Change::Constraint(ConstraintChange::SetExclusion { table: t, name: n, .. })
        if t == table && n == key)
}

/// Whether an exclusion constraint's keys, payload or predicate hold `column`.
pub(super) fn exclusion_names(
    x: &pbps_model::ExclusionConstraint,
    column: &ColumnName,
    dialect: &(impl Dialect + ?Sized),
) -> bool {
    holds_column(
        x.keys.iter().map(|k| &k.key.key),
        &x.include,
        x.filter.as_deref(),
        column,
        dialect,
    )
}

/// Whether an index's keys, payload or predicate, an exclusion's backing index
/// among them, hold `column`.
///
/// A key's expression and the predicate are asked of the dialect's own column
/// scan, the one an index key's input columns are asked of
/// ([`Dialect::generation_may_read_column`]): it reads quoted identifiers by
/// the engine's rules (a hyphen, a space, a doubled quote, a mixed case), and
/// leaves string literals and comments out, so the name inside a literal is not
/// a reference. It over-approximates (a function or a field of the same name
/// counts), which is the safe side of a guard.
pub(super) fn holds_column<'a>(
    keys: impl IntoIterator<Item = &'a pbps_model::IndexKey>,
    include: &[ColumnName],
    filter: Option<&str>,
    column: &ColumnName,
    dialect: &(impl Dialect + ?Sized),
) -> bool {
    let reads = |text: &str| dialect.generation_may_read_column(text, column);
    keys.into_iter().any(|key| match key {
        pbps_model::IndexKey::Column(c) => c == column,
        pbps_model::IndexKey::Expression(text) => reads(text),
    }) || include.contains(column)
        || filter.is_some_and(reads)
}
