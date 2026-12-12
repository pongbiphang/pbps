//! Connected role-drop ordering, within the places those drops already hold
//! (DEC-1959.1). No expansion and no movement of another kind of change.

use std::collections::BTreeMap;

use pbps_model::RoleChange;
use pbps_model::resolver::OrderReason;
use pbps_model::{Change, ChangeSet};

use super::{Schedule, Source};

/// Orders drops whose memberships the caller has read and written into them.
/// The role-only projection lets `settle` reorder them without carrying any
/// non-role step across a drop, even when their slots are interleaved.
pub fn role_drops(mut changes: super::PlanningPlan) -> Result<super::PlanningPlan, String> {
    let slots: Vec<_> = changes
        .changes
        .iter()
        .enumerate()
        .filter_map(|(i, p)| {
            matches!(p.change, Change::Role(RoleChange::DropRole { .. })).then_some(i)
        })
        .collect();
    let drops = ChangeSet {
        changes: slots.iter().map(|&i| changes.changes[i].clone()).collect(),
    };
    let schedule = constraints(&drops);
    let settled = schedule
        .settle_raw(drops.clone())
        .map_err(|refusal| refusal.describe(&drops))?;
    let origins: Vec<_> = slots
        .iter()
        .map(|&at| changes.origins[at].clone())
        .collect();
    for ((slot, drop), &from) in slots
        .into_iter()
        .zip(settled.changes.changes)
        .zip(&settled.sequence)
    {
        changes.payload.changes[slot] = drop;
        changes.origins[slot] = origins[from].clone();
    }
    changes.invalidate();
    Ok(changes)
}

fn constraints(drops: &ChangeSet) -> Schedule {
    let mut schedule = Schedule::new(drops.changes.len());
    let mut by_name = BTreeMap::new();
    for (i, p) in drops.changes.iter().enumerate() {
        let Change::Role(RoleChange::DropRole { name, .. }) = &p.change else {
            unreachable!("the projection contains only role drops");
        };
        by_name.insert(name, i);
    }
    // Only a holder orders a drop: it removes its member before the member
    // is dropped (DECISIONS 127). A member sinks to after its own holder,
    // not after a whole layer, and a later drop that waits for nothing can
    // pass it: no other order between two drops is needed, and none is kept.
    for (i, p) in drops.changes.iter().enumerate() {
        let Change::Role(RoleChange::DropRole { members, .. }) = &p.change else {
            unreachable!("the projection contains only role drops");
        };
        for member in members {
            if let Some(&j) = by_name.get(member) {
                schedule.edge(i, j, Source::Catalog, OrderReason::Authorization);
            }
        }
    }
    schedule
}

#[cfg(test)]
mod tests;
