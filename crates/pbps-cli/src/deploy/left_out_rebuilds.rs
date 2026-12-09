//! A retype or a drop under what a managed read leaves out (DEC-3286.1).
//!
//! An exclusion constraint under an unmanaged package's operator class is not
//! in the recorded state, so [`pbps_diff::schema_diff`]'s hazard pass cannot
//! see it when a column it holds is retyped, has its generation expression set
//! or is dropped. The engine rebuilds it in place under an exclusive lock on a
//! retype, failing the statement if the rows refuse it, and takes it with the
//! column on a drop, in no statement of the plan (measured on 16 and 18). A
//! managed one is restated or refused by name; the definition of this one is
//! not held, so the plan is refused, naming it. An index is rebuilt or dropped
//! silently for a managed one too, and its cost is already in the estimate.

use super::*;
use pbps_model::plan_names::{At, PlanNames};
use pbps_model::{Change, ColumnChange};

/// The catalog's name of each column the plan retypes, sets the generation
/// expression of, or drops, as the target has it before the plan runs. Each
/// change names its column as it is when that change runs, so a column renamed
/// before or after is looked up at the change.
pub(crate) fn changed_columns(
    cs: &pbps_model::ChangeSet,
    ids: &IdsFile,
) -> anyhow::Result<Vec<(TableName, pbps_model::ColumnName)>> {
    let mut out = BTreeSet::new();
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
        out.insert((stored.table, stored.name));
    }
    Ok(out.into_iter().collect())
}

/// Refuses a retype or a drop of a column that an exclusion the recorded state
/// does not hold also holds. `recorded` is the state the plan changes from.
pub(crate) fn refuse_left_out_exclusions(
    found: &[pbps_pg::catalog::ExclusionOverColumn],
    recorded: &Schema,
    label: &str,
) -> anyhow::Result<()> {
    let left_out: Vec<String> = found
        .iter()
        .filter(|x| {
            !recorded
                .tables
                .get(&x.table)
                .is_some_and(|t| t.exclude.keys().any(|name| name.raw() == x.name))
        })
        .map(|x| {
            format!(
                "exclusion constraint `{}` on `{}` holds column `{}`",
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
        "`{label}`: this plan retypes a column, sets a generated column's expression, or drops \
         a column that {n} exclusion constraint(s) this project does not hold also hold: the \
         engine rebuilds each in place under an exclusive lock on a retype, failing the \
         statement if its rows refuse it, and drops it with the column on a drop, in no \
         statement of the plan:\n  {list}\nThey use an operator class or operator of an \
         extension this project does not manage, which `pull` names (DEC-3286.1). Manage the \
         extension (`pbps pull --extension <name>`) so the constraint is declared and stated, \
         or drop the constraint outside this project first.",
        n = left_out.len(),
        list = left_out.join("\n  "),
        label = pbps_model::escape::Escaped(label),
    );
}
