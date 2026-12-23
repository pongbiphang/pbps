//! Existing companion placement and partition splitting. The ordering
//! boundary owns these writes; callers supply declarations and lexical facts.
use pbps_dialect::Dialect;
use pbps_model::ColumnChange;
use pbps_model::GrantChange;
use pbps_model::ModuleChange;
use pbps_model::PartitionChange;
use pbps_model::RoleChange;
use pbps_model::RowChange;
use pbps_model::TableChange;
use pbps_model::{Change, ColumnRef, ModuleId, PlannedChange, Schema, TableName, ValueSource};
use std::collections::{BTreeMap, BTreeSet};

/// Removed companions retain their exact source mapping until restoration.
pub struct PublicDecisions(Vec<Held>);

/// One held `PublicExecution` step with the routine it grants, read once when it
/// is taken out so that putting it back asks nothing of the change again.
struct Held {
    step: PlannedChange,
    origin: pbps_model::operation::Origin,
    identity: Option<pbps_model::operation::Operation>,
    routine: ModuleId,
}

pub fn take_public_execution(cs: &mut super::PlanningPlan) -> PublicDecisions {
    if let Some(identities) = &cs.identities {
        cs.allocator.reserve(identities);
    }
    let tracked = cs.identities.is_some();
    let identities = cs
        .identities
        .take()
        .map(|ops| ops.iter().cloned().map(Some).collect::<Vec<_>>())
        .unwrap_or_else(|| vec![None; cs.changes.len()]);
    assert_eq!(identities.len(), cs.changes.len());
    let mut decisions = Vec::new();
    let mut retained = Vec::new();
    for ((step, origin), identity) in std::mem::take(&mut cs.payload.changes)
        .into_iter()
        .zip(std::mem::take(&mut cs.origins))
        .zip(identities)
    {
        if let Change::Permission(GrantChange::PublicExecution { routine, .. }) = &step.change {
            decisions.push(Held {
                routine: ModuleId::Routine(routine.clone()),
                step,
                origin,
                identity,
            });
            continue;
        }
        cs.payload.changes.push(step);
        cs.origins.push(origin);
        if tracked {
            retained.push(identity.expect("tracked step retains its event"));
        }
    }
    if tracked {
        cs.identities = Some(pbps_model::operation::Operations::from_operations(retained));
    }
    cs.invalidate();
    PublicDecisions(decisions)
}

/// Puts each held step back: right after the last module that creates or alters
/// its routine, else before the first role, grant or data-mode step, else at
/// the end. Where several land in one gap, the ones placed after a module come
/// first and in reverse order of holding, each taking the place right after the
/// module, then the ones placed before an anchor or at the end in order of
/// holding: what putting them back one at a time did. One pass over the steps
/// finds every place and one merge builds the result, so the cost is that of
/// the plan and not of its steps times its decisions (#3623: 9,000 of them read
/// 121 million steps and shifted the vector 9,000 times).
pub fn settle_public_execution(cs: &mut super::PlanningPlan, decisions: PublicDecisions) {
    // Most plans hold none: nothing moves, so nothing is read or rebuilt.
    if decisions.0.is_empty() {
        cs.invalidate();
        return;
    }
    let n = cs.changes.len();
    let mut last_module: BTreeMap<&ModuleId, usize> = BTreeMap::new();
    let mut anchor: Option<usize> = None;
    for (at, p) in cs.changes.iter().enumerate() {
        if let Change::Module(
            ModuleChange::CreateModule { id, .. } | ModuleChange::AlterModule { id, .. },
        ) = &p.change
        {
            last_module.insert(id, at);
        } else if matches!(
            p.change,
            Change::Role(RoleChange::CreateRole { .. })
                | Change::Permission(GrantChange::Grant { .. })
                | Change::Row(RowChange::SetDataMode { .. })
                | Change::Row(RowChange::SetEnsureKeys { .. })
        ) {
            anchor.get_or_insert(at);
        }
    }
    // Per gap (the number of the step it precedes, `n` for the end): the held
    // steps put right after a module, and those put before an anchor or last.
    let mut gaps: BTreeMap<usize, (Vec<usize>, Vec<usize>)> = BTreeMap::new();
    for (held, decision) in decisions.0.iter().enumerate() {
        match last_module.get(&decision.routine) {
            Some(module) => gaps.entry(module + 1).or_default().0.push(held),
            None => gaps.entry(anchor.unwrap_or(n)).or_default().1.push(held),
        }
    }
    let mut held: Vec<Option<Held>> = decisions.0.into_iter().map(Some).collect();
    let old_changes = std::mem::take(&mut cs.payload.changes);
    let old_origins = std::mem::take(&mut cs.origins);
    let old_identities = cs
        .identities
        .take()
        .map(|ops| ops.iter().cloned().collect::<Vec<_>>());
    let mut changes = Vec::with_capacity(n + held.len());
    let mut origins = Vec::with_capacity(n + held.len());
    let mut identities = old_identities.as_ref().map(|_| Vec::new());
    let mut old = old_changes.into_iter().zip(old_origins).zip(
        old_identities
            .into_iter()
            .flatten()
            .map(Some)
            .chain(std::iter::repeat(None)),
    );
    for gap in 0..=n {
        if let Some((after_module, last)) = gaps.get(&gap) {
            for &slot in after_module.iter().rev().chain(last) {
                let Held {
                    step,
                    origin,
                    identity,
                    ..
                } = held[slot].take().expect("each held step is placed once");
                changes.push(step);
                origins.push(origin);
                if let Some(identities) = &mut identities {
                    identities.push(identity.expect("a held tracked step returns with its event"));
                }
            }
        }
        if gap < n {
            let ((step, origin), identity) = old.next().expect("a step for each gap but the last");
            changes.push(step);
            origins.push(origin);
            if let (Some(identities), Some(identity)) = (&mut identities, identity) {
                identities.push(identity);
            }
        }
    }
    cs.payload.changes = changes;
    cs.origins = origins;
    cs.identities = identities.map(pbps_model::operation::Operations::from_operations);
    cs.invalidate();
}

fn insert_identity(
    cs: &mut super::PlanningPlan,
    at: usize,
    identity: Option<pbps_model::operation::Operation>,
) {
    if let Some(operations) = &cs.identities {
        let mut retained = operations.iter().cloned().collect::<Vec<_>>();
        retained.insert(
            at,
            identity.expect("a held tracked step returns with its event"),
        );
        cs.identities = Some(pbps_model::operation::Operations::from_operations(retained));
    }
}

pub fn split_moving_defaults(
    cs: &mut super::PlanningPlan,
    declared: &Schema,
    dialect: &(impl Dialect + ?Sized),
    functions: &[(String, usize)],
) {
    let called_after = |text: &str, at: usize| {
        // The text is read once, not once for every function of the plan (#3623).
        let names = dialect.generation_names_of(text);
        functions
            .iter()
            .filter(|(f, created)| {
                *created > at && names.may_call(f) && dialect.generation_may_call(text, f)
            })
            .map(|(_, created)| *created)
            .max()
    };
    let late: BTreeSet<ColumnRef> = cs
        .changes
        .iter()
        .enumerate()
        .filter_map(|(j, p)| {
            let Change::Column(ColumnChange::AddColumn {
                table,
                name,
                column,
                ..
            }) = &p.change
            else {
                return None;
            };
            column_expression(column)
                .and_then(|text| called_after(text, j))
                .map(|_| table.column(name))
        })
        .collect();
    // Each split change, with the place it goes right after.
    let mut sets: Vec<(usize, Change, pbps_model::operation::Origin)> = Vec::new();
    for (i, p) in cs.payload.changes.iter_mut().enumerate() {
        let Change::Table(TableChange::CreateTable {
            uid,
            name,
            table,
            beside_default: Some(_),
            moves_at_most: _,
        }) = &mut p.change
        else {
            continue;
        };
        let Some(of) = table.partition_of.as_mut() else {
            continue;
        };
        let parent = of.parent.clone();
        let before = sets.len();
        for (column, own) in &mut of.columns {
            let added_late = late.contains(&parent.column(column));
            let after = own
                .default
                .as_deref()
                .and_then(|text| called_after(text, i));
            if (after.is_some() || added_late)
                && let Some(to) = own.default.take()
            {
                sets.push((
                    after.unwrap_or(i),
                    Change::Partition(PartitionChange::SetPartitionDefault {
                        uid: uid.clone(),
                        table: name.clone(),
                        parent: parent.clone(),
                        column: column.clone(),
                        from: None,
                        to: Some(to),
                        fallback: parent_default(declared, name, column.raw()),
                    }),
                    pbps_model::operation::Origin::Restoration(cs.origins[i].source()),
                ));
            }
            if added_late && std::mem::take(&mut own.not_null) {
                sets.push((
                    i,
                    Change::Partition(PartitionChange::SetPartitionNotNull {
                        uid: uid.clone(),
                        table: name.clone(),
                        column: column.clone(),
                        not_null: true,
                    }),
                    pbps_model::operation::Origin::Restoration(cs.origins[i].source()),
                ));
            }
        }
        of.columns.retain(|_, c| c.default.is_some() || c.not_null);
        if sets.len() > before {
            p.risks = dialect.change_risks(&p.change);
        }
    }
    // Each right after its place, inserted from the last place back so that
    // the earlier places still hold; two after one place keep their order.
    // One split off for a column the parent adds names that column, so the
    // reorder holds it behind the column as it would have held the create.
    sets.sort_by_key(|(after, _, _)| *after);
    let sets: Vec<_> = sets
        .into_iter()
        .rev()
        .map(|(at, change, origin)| (at, planned(change, dialect), origin))
        .collect();
    if let Some(identities) = &cs.identities {
        let prior = identities.with_steps(&cs.payload.changes);
        cs.allocator.reserve(&prior);
        let added = cs.allocator.allocate(
            sets.iter()
                .map(|(_, p, origin)| (origin.clone(), p.clone())),
        );
        cs.identities = Some(prior);
        for ((after, _, _), identity) in sets.iter().zip(added.iter()) {
            insert_identity(cs, after + 1, Some(identity.clone()));
        }
    }
    for (after, part, origin) in sets {
        cs.payload.changes.insert(after + 1, part);
        cs.origins.insert(after + 1, origin);
    }
    cs.invalidate();
}

fn column_expression(column: &pbps_model::Column) -> Option<&str> {
    match &column.value_source {
        ValueSource::Default(default) => Some(default),
        ValueSource::Generated(generated) => Some(&generated.expression),
        ValueSource::None | ValueSource::Identity(_) | ValueSource::Sequence(_) => None,
    }
}

fn parent_default(declared: &Schema, table: &TableName, column: &str) -> Option<String> {
    let of = partition_of(declared, table)?;
    match &declared
        .tables
        .get(&of.parent)?
        .columns
        .get(column)?
        .value_source
    {
        ValueSource::Default(default) => Some(default.clone()),
        ValueSource::None
        | ValueSource::Identity(_)
        | ValueSource::Sequence(_)
        | ValueSource::Generated(_) => None,
    }
}

fn partition_of<'a>(
    declared: &'a Schema,
    table: &TableName,
) -> Option<&'a pbps_model::PartitionOf> {
    declared.tables.get(table)?.partition_of.as_ref()
}

fn planned(change: Change, dialect: &(impl Dialect + ?Sized)) -> PlannedChange {
    let mut part = PlannedChange::new(change);
    part.risks = dialect.change_risks(&part.change);
    part
}

#[cfg(test)]
mod identity_tests {
    use super::*;
    use pbps_model::GrantChange;
    use pbps_model::operation::{Operations, Origin, Source};
    use pbps_model::{ChangeSet, PublicAccess, RoutineOrigin};
    fn public(name: &str) -> PlannedChange {
        let ModuleId::Routine(routine) = format!("app.{name}()").parse().unwrap() else {
            panic!()
        };
        PlannedChange::new(Change::Permission(GrantChange::PublicExecution {
            routine,
            access: PublicAccess::Revoked,
            origin: RoutineOrigin::Rebuilt,
        }))
    }
    #[test]
    fn held_public_events_reserve_ids_even_when_no_operations_remain_visible() {
        let rebinding = Source::Rebinding(pbps_model::resolver::Surface::Module(
            "app.g()".parse().unwrap(),
        ));
        let origins = vec![Origin::Whole(0), Origin::Restoration(rebinding.clone())];
        let mut plan = crate::order::propose(ChangeSet {
            changes: vec![public("f"), public("g")],
        });
        plan.origins = origins;
        let original = Operations::expanded(
            plan.logical,
            plan.origins
                .iter()
                .cloned()
                .zip(plan.changes.iter().cloned()),
        );
        plan.identities = Some(original.clone());
        let held = take_public_execution(&mut plan);
        assert!(plan.changes.is_empty());
        assert!(plan.identities.as_ref().unwrap().is_empty());
        let settled = crate::order::Schedule::new(0).settle(plan).unwrap();
        let plan: crate::order::PlanningPlan = crate::order::plan::state(settled.changes);
        let mut plan =
            crate::order::writebacks::PlanningInput::new(vec![public("h")]).append_to(plan);
        let first = plan.identities.as_ref().unwrap().as_slice()[0].clone();
        let extra = plan
            .allocator
            .allocate([(Origin::Restoration(rebinding), public("i"))]);
        let added =
            Operations::from_operations(std::iter::once(first).chain(extra.iter().cloned()));
        plan.payload.changes = added.iter().map(|o| o.planned().clone()).collect();
        plan.origins = added.iter().map(|o| o.origin().clone()).collect();
        plan.identities = Some(added.clone());
        settle_public_execution(&mut plan, held);
        let done = plan.identities.as_ref().unwrap();
        let ids: BTreeSet<_> = done.iter().map(|o| o.id()).collect();
        assert_eq!(ids.len(), 4, "held and new events must never share an ID");
        for op in original.iter() {
            let retained = done
                .iter()
                .find(|candidate| candidate.id() == op.id())
                .unwrap();
            assert_eq!(retained.planned(), op.planned());
            assert_eq!(retained.logical_origin(), op.logical_origin());
        }
        assert!(added.as_slice()[0].id().source() > original.as_slice()[1].id().source());
        assert_eq!(
            added.as_slice()[1].id().source(),
            original.as_slice()[1].id().source()
        );
        assert!(added.as_slice()[1].id().part() > original.as_slice()[1].id().part());
        assert_eq!(done.len(), plan.changes.len());
    }
    #[test]
    fn untracked_public_companions_keep_the_existing_untracked_route() {
        let mut plan = crate::order::propose(ChangeSet {
            changes: vec![public("f")],
        });
        let expected = plan.changes().clone();
        let held = take_public_execution(&mut plan);
        assert!(plan.identities.is_none());
        settle_public_execution(&mut plan, held);
        assert_eq!(plan.changes(), &expected);
        assert!(plan.identities.is_none());
    }
}

#[cfg(test)]
mod placement_tests {
    use super::*;
    use pbps_model::operation::Origin;
    use pbps_model::{ChangeSet, Module, ModuleKind, PublicAccess, RoutineOrigin};

    fn routine(i: usize) -> pbps_model::RoutineId {
        let ModuleId::Routine(routine) = format!("app.f{i}()").parse().unwrap() else {
            panic!()
        };
        routine
    }

    fn module(i: usize, create: bool) -> PlannedChange {
        let id = ModuleId::Routine(routine(i));
        let module = Box::new(Module {
            kind: ModuleKind::Function,
            definition: String::new(),
            description: None,
            options: Default::default(),
        });
        PlannedChange::new(Change::Module(if create {
            ModuleChange::CreateModule { id, module }
        } else {
            ModuleChange::AlterModule {
                id,
                module,
                edit: pbps_model::ModuleEdit::Replace,
                restate: Default::default(),
            }
        }))
    }

    fn role(i: usize) -> PlannedChange {
        PlannedChange::new(Change::Role(RoleChange::CreateRole {
            uid: format!("r_{i:06}").parse().unwrap(),
            name: format!("role{i}").into(),
        }))
    }

    fn other() -> PlannedChange {
        PlannedChange::new(Change::Module(ModuleChange::DropModule {
            id: ModuleId::Routine(routine(9)),
            kind: ModuleKind::Function,
        }))
    }

    fn public(i: usize) -> PlannedChange {
        PlannedChange::new(Change::Permission(GrantChange::PublicExecution {
            routine: routine(i),
            access: PublicAccess::Revoked,
            origin: RoutineOrigin::Rebuilt,
        }))
    }

    /// What putting the held steps back one at a time did, before #3623: kept as
    /// the oracle the one-pass merge is held to.
    fn one_at_a_time(cs: &mut super::super::PlanningPlan, decisions: PublicDecisions) {
        for held in decisions.0 {
            let at = cs
                .changes
                .iter()
                .rposition(|p| {
                    matches!(&p.change,
                    Change::Module(ModuleChange::CreateModule { id: x, .. }) | Change::Module(ModuleChange::AlterModule { id: x, .. }) if *x == held.routine)
                })
                .map(|i| i + 1)
                .or_else(|| {
                    cs.changes.iter().position(|p| {
                        matches!(
                            p.change,
                            Change::Role(RoleChange::CreateRole { .. })
                                | Change::Permission(GrantChange::Grant { .. })
                                | Change::Row(RowChange::SetDataMode { .. })
                                | Change::Row(RowChange::SetEnsureKeys { .. })
                        )
                    })
                })
                .unwrap_or(cs.changes.len());
            cs.payload.changes.insert(at, held.step);
            cs.origins.insert(at, held.origin);
        }
        cs.invalidate();
    }

    /// A plan of `steps` and the held steps for `routines`, each step labelled by
    /// its origin so that the order of the result can be read.
    fn plan(
        steps: Vec<PlannedChange>,
        routines: &[usize],
    ) -> (super::super::PlanningPlan, PublicDecisions) {
        let mut plan = crate::order::propose(ChangeSet { changes: steps });
        let held = routines
            .iter()
            .enumerate()
            .map(|(k, &i)| Held {
                step: public(i),
                origin: Origin::Whole(1000 + k),
                identity: None,
                routine: ModuleId::Routine(routine(i)),
            })
            .collect();
        plan.origins = (0..plan.changes.len()).map(Origin::Whole).collect();
        (plan, PublicDecisions(held))
    }

    fn order(plan: &super::super::PlanningPlan) -> Vec<String> {
        plan.origins.iter().map(|o| format!("{o:?}")).collect()
    }

    /// A deterministic generator: the cases are fixed, not sampled.
    fn next(state: &mut u64) -> usize {
        *state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (*state >> 33) as usize
    }

    #[test]
    fn the_merge_puts_the_held_steps_where_one_at_a_time_did() {
        let mut state = 7;
        let mut anchored = 0;
        let mut after_module = 0;
        for case in 0..400 {
            let n = next(&mut state) % 9;
            let steps: Vec<_> = (0..n)
                .map(|_| match next(&mut state) % 5 {
                    0 => module(next(&mut state) % 4, true),
                    1 => module(next(&mut state) % 4, false),
                    2 => role(case),
                    _ => other(),
                })
                .collect();
            // Routines 0-3 may have a module in the plan; 4-5 never do.
            let routines: Vec<_> = (0..next(&mut state) % 7)
                .map(|_| next(&mut state) % 6)
                .collect();
            let (mut fast, fast_held) = plan(steps.clone(), &routines);
            let (mut slow, slow_held) = plan(steps, &routines);
            settle_public_execution(&mut fast, fast_held);
            one_at_a_time(&mut slow, slow_held);
            assert_eq!(order(&fast), order(&slow), "case {case}: {routines:?}");
            assert_eq!(fast.changes, slow.changes, "case {case}");
            anchored += usize::from(
                fast.changes
                    .iter()
                    .any(|p| matches!(p.change, Change::Role(RoleChange::CreateRole { .. }))),
            );
            after_module += usize::from(!routines.is_empty());
        }
        assert!(
            anchored > 50 && after_module > 50,
            "the cases cover both rules"
        );
    }

    #[test]
    fn held_steps_of_one_routine_come_back_in_reverse_after_its_module_and_in_order_before_an_anchor()
     {
        // After a module: the last held is first. With none: in order of holding.
        let (mut plan, held) = plan(vec![module(0, true), role(1), other()], &[0, 0, 5, 5]);
        settle_public_execution(&mut plan, held);
        assert_eq!(
            order(&plan),
            [
                "Whole(0)",
                "Whole(1001)",
                "Whole(1000)",
                "Whole(1002)",
                "Whole(1003)",
                "Whole(1)",
                "Whole(2)"
            ]
        );
        // Negative: no step is lost or repeated.
        assert_eq!(plan.changes.len(), 7);
    }

    #[test]
    fn a_plan_with_nothing_held_is_left_as_it_was() {
        let (mut plan, held) = plan(vec![module(0, true), other()], &[]);
        settle_public_execution(&mut plan, held);
        assert_eq!(order(&plan), ["Whole(0)", "Whole(1)"]);
    }
}
