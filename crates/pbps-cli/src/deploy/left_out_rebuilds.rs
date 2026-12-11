//! A retype or a drop under what a managed read leaves out (DEC-3286.1).
//!
//! An index or an exclusion constraint under an unmanaged package's operator
//! class is not in the recorded state, so [`pbps_diff::schema_diff`]'s hazard
//! pass cannot see it when a column it holds is changed. A drop takes either
//! with the column, in no statement of the plan, and a plan that dropped it
//! before this read left it out carried a `DropIndex` for it (measured on 16
//! and 18): the plan is refused, naming each. A retype that rebuilds an
//! exclusion does so in place under an exclusive lock, failing the statement if
//! the rows refuse it; a managed one is restated or refused by name, and the
//! definition of this one is not held, so that plan is refused too. One that
//! keeps the stored bytes and the operator class leaves its index file alone
//! (`pbps_pg::estimate::change_rebuilds_index`, measured on 16 and 18) and is
//! not refused. A retype rebuilds an index silently, for a managed one too, and
//! its cost is already in the estimate (DEC-2448.4): it is not refused.

use super::*;
use pbps_model::plan_names::{At, PlanNames};
use pbps_model::{Change, ColumnChange};

/// A column the plan retypes, sets the generation expression of, or drops.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct ChangedColumn {
    /// The catalog's names for it, as the target has them before the plan runs.
    pub table: TableName,
    pub column: pbps_model::ColumnName,
    /// The plan drops it, whatever else it does to it first.
    pub dropped: bool,
    /// The plan retypes it or sets its generation expression, which rebuilds
    /// every index with a predicate or an expression key that holds it.
    pub altered: bool,
    /// A change of the plan makes the engine rebuild the indexes over it
    /// (`pbps_pg::estimate::change_rebuilds_index`): a retype that keeps the
    /// stored bytes and the operator class does not.
    pub rebuilt: bool,
}

/// Each column the plan retypes, sets the generation expression of, or drops,
/// as the target names it before the plan runs. Each change names its column
/// as it is when that change runs, so a column renamed before or after is
/// looked up at the change.
pub(crate) fn changed_columns(
    cs: &pbps_model::ChangeSet,
    ids: &IdsFile,
) -> anyhow::Result<Vec<ChangedColumn>> {
    let mut out: BTreeMap<(TableName, pbps_model::ColumnName), (bool, bool, bool)> =
        BTreeMap::new();
    let mut names = None;
    for (at, p) in cs.changes.iter().enumerate() {
        let dropped = if let Change::Column(ColumnChange::DropColumn { column, .. }) = &p.change {
            Some(column)
        } else {
            None
        };
        let Some(column) = dropped.or_else(|| pbps_diff::retyped_column(&p.change)) else {
            continue;
        };
        let names = match &names {
            Some(names) => names,
            None => names.insert(PlanNames::of(&cs.changes, ids)?),
        };
        let stored = names
            .stored_column(column, At::Before(at))
            .unwrap_or_else(|| column.clone());
        let (was_dropped, was_altered, was_rebuilt) =
            out.entry((stored.table, stored.name)).or_default();
        *was_dropped |= dropped.is_some();
        *was_altered |= dropped.is_none();
        *was_rebuilt |= dropped.is_none() && pbps_pg::estimate::change_rebuilds_index(&p.change);
    }
    Ok(out
        .into_iter()
        .map(
            |((table, column), (dropped, altered, rebuilt))| ChangedColumn {
                table,
                column,
                dropped,
                altered,
                rebuilt,
            },
        )
        .collect())
}

/// Refuses a drop of a column that an index or an exclusion constraint the
/// recorded state does not hold also holds, and a retype that rebuilds the
/// index of one an exclusion does. `recorded` is the state the plan changes
/// from, and `managed` the packages its identities name.
///
/// A part is left out only where the managed read leaves it out: on a table the
/// recorded identities hold, and under a class or an operator of a package they
/// do not name. What another tool made, a `partitions: external` partition's own
/// index, is no part of this project and the engine drops it with its column as
/// the plan intends (#1533).
pub(crate) fn refuse_left_out_parts(
    found: &[pbps_pg::catalog::PartOverColumn],
    changed: &[ChangedColumn],
    recorded: &Schema,
    managed: &BTreeSet<pbps_model::ObjectLocalName>,
    label: &str,
) -> anyhow::Result<()> {
    use pbps_pg::catalog::PartKind;
    let changed_as = |x: &pbps_pg::catalog::PartOverColumn, hits: fn(&ChangedColumn) -> bool| {
        changed
            .iter()
            .any(|c| hits(c) && c.table == x.asked && c.column == x.column)
    };
    let dropped = |x: &_| changed_as(x, |c| c.dropped);
    // An index with a predicate or an expression is never reused across a
    // retype; any other one is when the bytes and the operator class stay.
    let rebuilt = |x: &pbps_pg::catalog::PartOverColumn| {
        changed_as(x, |c| c.rebuilt) || (x.rebuilt_by_any_retype && changed_as(x, |c| c.altered))
    };
    let mut unmanaged: BTreeSet<&str> = BTreeSet::new();
    let left_out: Vec<String> = found
        .iter()
        .filter(|x| {
            let Some(held) = recorded.tables.get(&x.table) else {
                return false;
            };
            let missing: Vec<&str> = x
                .packages
                .iter()
                .map(String::as_str)
                .filter(|package| !managed.iter().any(|m| m.raw() == *package))
                .collect();
            let left = !missing.is_empty()
                && match x.kind {
                    // A retype that keeps the bytes and the operator class
                    // leaves the exclusion's index alone, so its rows cannot
                    // refuse it.
                    PartKind::Exclusion => {
                        (dropped(x) || rebuilt(x))
                            && !held.exclude.keys().any(|name| name.raw() == x.name)
                    }
                    // An index is rebuilt silently by a retype; only a drop
                    // takes it unseen.
                    PartKind::Index => {
                        dropped(x) && !held.indexes.keys().any(|name| name.raw() == x.name)
                    }
                };
            if left {
                unmanaged.extend(missing);
            }
            left
        })
        .map(|x| {
            format!(
                "{} `{}` on `{}` holds column `{}`",
                match x.kind {
                    PartKind::Exclusion => "exclusion constraint",
                    PartKind::Index => "index",
                },
                pbps_model::escape::Escaped(&x.name),
                x.table.shown(),
                x.column.shown()
            )
        })
        .collect();
    if left_out.is_empty() {
        return Ok(());
    }
    bail!(
        "`{label}`: this plan drops a column, or retypes one or sets a generated column's \
         expression, that {n} index(es) or exclusion constraint(s) this project does not hold \
         also hold: a drop takes each with the column, and a retype rebuilds an exclusion in \
         place under an exclusive lock, failing the statement if its rows refuse it, in no \
         statement of the plan:\n  {list}\nThey use an operator class or operator of an \
         extension this project does not manage, which `pull` names (DEC-3286.1). Manage it so \
         the part is declared and stated: {manage}, or drop the part outside this project first.",
        n = left_out.len(),
        list = left_out.join("\n  "),
        manage = crate::adopt::manage_packages_command(unmanaged.iter().copied()),
        label = pbps_model::escape::Escaped(label),
    );
}
