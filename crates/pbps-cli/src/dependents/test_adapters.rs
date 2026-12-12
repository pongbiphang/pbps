#![cfg(test)]
//! The deployment passes over a fixture's raw change list, each run as the
//! planner runs it.
use super::*;
use pbps_diff::order::deployment;
use pbps_model::GrantChange;

pub(super) fn weave(
    cs: &mut ChangeSet,
    found: &BTreeMap<ModuleId, Vec<Dependent>>,
    declared: &Schema,
    sources: Sources<'_>,
    dialect: &dyn crate::certified_fixture::FixtureEmission,
) -> Result<usize, String> {
    let woven = crate::test_planning(cs, |plan| {
        deployment::weave(plan, found, declared, sources, dialect, &Default::default())
    });
    // The `rebuilt` seal (DEC-2563.13) only marks how a step is validated,
    // and only a check added after the routine it calls may carry it.
    for p in &cs.changes {
        if p.strategy.revalidate == pbps_model::Revalidate::Rebuilt {
            assert!(
                matches!(
                    p.change,
                    Change::Constraint(ConstraintChange::AddCheck { .. })
                ),
                "{p:?}"
            );
        }
    }
    woven
}
pub(super) fn split_new_tables(
    cs: &mut ChangeSet,
    ids: &[&IdsFile],
    deps: &ModuleDeps,
    dialect: &dyn crate::certified_fixture::FixtureEmission,
) -> Result<usize, String> {
    crate::test_planning(cs, |plan| {
        deployment::split_new_tables(plan, ids, deps, dialect)
    })
}
pub(super) fn before_its_partitions_indexes(
    cs: &mut ChangeSet,
    declared: &Schema,
    dialect: &dyn crate::certified_fixture::FixtureEmission,
) -> Result<(), String> {
    crate::test_planning(cs, |plan| {
        deployment::before_its_partitions_indexes(plan, declared, dialect)
    })
}
pub(super) fn after_the_rows_that_leave(
    cs: &mut ChangeSet,
    declared: &Schema,
) -> Result<(), String> {
    crate::test_planning(cs, |plan| {
        deployment::after_the_rows_that_leave(plan, declared)
    })
}
pub(super) fn after_their_parents_defaults(
    cs: &mut ChangeSet,
    declared: &Schema,
    ids: &[&IdsFile],
    dialect: &dyn crate::certified_fixture::FixtureEmission,
) -> Result<usize, String> {
    crate::test_planning(cs, |plan| {
        deployment::after_their_parents_defaults(plan, declared, ids, dialect)
    })
}
pub(super) fn after_the_rebuilds(
    cs: &mut ChangeSet,
    released: &BTreeSet<ColumnRef>,
    deps: &ModuleDeps,
    declared: &pbps_model::Schema,
    schedule: Schedule,
    dialect: &dyn crate::certified_fixture::FixtureEmission,
) -> Result<usize, String> {
    crate::test_planning(cs, |plan| {
        deployment::after_the_rebuilds(plan, released, deps, declared, schedule, dialect)
    })
}
pub(super) fn split_moving_defaults(
    cs: &mut ChangeSet,
    declared: &Schema,
    dialect: &dyn crate::certified_fixture::FixtureEmission,
) {
    let functions = function_creates(cs);
    crate::test_planning(cs, |plan| {
        pbps_diff::order::split_moving_defaults(plan, declared, dialect, &functions)
    })
}
pub(super) fn after_their_functions(
    cs: &mut ChangeSet,
    deps: &ModuleDeps,
    partitions: &Partitions,
) -> Result<usize, String> {
    crate::test_planning(cs, |plan| {
        deployment::after_their_functions(plan, deps, partitions, &pbps_pg::Postgres::new())
    })
}

/// Every function the fixture creates or rebuilds, by the bare name a call
/// spells, with the position of its create: the input the planner computes
/// for `split_moving_defaults` before it calls it.
#[allow(clippy::wildcard_enum_match_arm)]
pub(super) fn function_creates(cs: &ChangeSet) -> Vec<(String, usize)> {
    cs.changes
        .iter()
        .enumerate()
        .filter_map(|(i, p)| match &p.change {
            Change::Module(ModuleChange::AlterModule { id, module, .. })
            | Change::Module(ModuleChange::CreateModule { id, module })
                if module.kind == ModuleKind::Function =>
            {
                id.referenced_name().map(|n| (n.name, i))
            }
            _ => None,
        })
        .collect()
}

pub(super) fn take_public_execution(cs: &mut ChangeSet) -> Vec<PlannedChange> {
    let observed = cs
        .changes
        .iter()
        .filter(|p| {
            matches!(
                p.change,
                Change::Permission(GrantChange::PublicExecution { .. })
            )
        })
        .cloned()
        .collect();
    crate::test_planning(cs, |plan| {
        pbps_diff::order::take_public_execution(plan);
    });
    observed
}
pub(super) fn settle_public_execution(cs: &mut ChangeSet, decisions: Vec<PlannedChange>) {
    // Reconstitute logical fixture input after its explicit raw draft edits;
    // no opaque token from a different candidate is reused.
    let mut input = cs.clone();
    input.changes.extend(decisions);
    let mut plan = pbps_diff::order::propose(input);
    let decisions = pbps_diff::order::take_public_execution(&mut plan);
    pbps_diff::order::settle_public_execution(&mut plan, decisions);
    *cs = plan.changes().clone();
}
