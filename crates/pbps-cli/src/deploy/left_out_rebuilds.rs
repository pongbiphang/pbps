//! A retype under what a managed read leaves out (DEC-3286.1).
//!
//! An exclusion constraint under an unmanaged package's operator class is not
//! in the recorded state, so [`pbps_diff::schema_diff`]'s hazard pass cannot
//! state its rebuild when a column it holds is retyped or has its generation
//! expression set: the engine rebuilds it in place, under an exclusive lock,
//! and fails the statement if the rows refuse it (measured on 16 and 18). The
//! definition is not held, so the plan cannot drop and restore it as it does a
//! managed one; the plan is refused, naming it. An index is rebuilt silently
//! for a managed one too, and its cost is already in the estimate.

use super::*;
use pbps_model::plan_names::{At, PlanNames};

/// The catalog's name of each column the plan retypes or sets the generation
/// expression of.
pub(crate) fn retyped_columns(
    cs: &pbps_model::ChangeSet,
    ids: &IdsFile,
) -> anyhow::Result<Vec<(TableName, pbps_model::ColumnName)>> {
    let mut out = BTreeSet::new();
    let mut names = None;
    for p in &cs.changes {
        let Some(column) = pbps_diff::retyped_column(&p.change) else {
            continue;
        };
        let names = match &names {
            Some(names) => names,
            None => names.insert(PlanNames::of(&cs.changes, ids)?),
        };
        let stored = names
            .stored_column(column, At::End)
            .unwrap_or_else(|| column.clone());
        out.insert((stored.table, stored.name));
    }
    Ok(out.into_iter().collect())
}

/// Refuses a retype of a column that an exclusion the recorded state does not
/// hold also holds. `recorded` is the state the plan changes from.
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
        "`{label}`: this plan retypes a column, or sets a generated column's expression, that \
         {n} exclusion constraint(s) this project does not hold also hold, and the engine would \
         rebuild each in place under an exclusive lock, failing the statement if its rows refuse \
         it:\n  {list}\nThey use an operator class or operator of an extension this project does \
         not manage, which `pull` names (DEC-3286.1). Manage the extension (`pbps pull \
         --extension <name>`) so the constraint is declared and its rebuild is stated, or drop \
         the constraint outside this project first.",
        n = left_out.len(),
        list = left_out.join("\n  "),
        label = pbps_model::escape::Escaped(label),
    );
}
