use pbps_model::operation::{
    Grantee, ModuleEdits, Operations, OwnerError, PlanOwners, Recorded, Resource, RowSide,
    Snapshot, Spelling, base_table_named, column_key,
};
use pbps_model::plan_names::PlanNames;
use pbps_model::{
    Change, ChangeSet, GrantTarget, IdsFile, ModuleChange, PlannedChange, Schema, TableName, Uid,
};

use super::super::finish::{
    FinishError,
    tests::{Stated, views},
};
use super::super::shadow::{Shadowed, Stage, judge};
use super::super::{Checks, Graph, Schedule, graph, verify};
use super::*;

/// Every pass before the final one, over a plan these tests state: the draft
/// settlement, the schedule and the shadow observer at each stage. None of
/// them may refuse or fail for a lifetime fact.
fn assert_soft(effects: &[Effects], baseline: &Baseline) {
    let changes: Vec<_> = (0..effects.len())
        .map(|i| {
            PlannedChange::new(Change::Module(ModuleChange::DropModule {
                id: format!("app.s{i}").parse().unwrap(),
                kind: pbps_model::ModuleKind::View,
            }))
        })
        .collect();
    let ops = Operations::of_plan(&changes, ModuleEdits::InPlace);
    let graph = graph(
        ops.as_slice(),
        effects,
        baseline,
        &Default::default(),
        Checks::ALL,
    );
    Schedule::of_graph(&graph, ops.as_slice())
        .settle_raw(ChangeSet { changes })
        .expect("no lifetime fact refuses an earlier order");
    let report =
        Shadowed::from_read_effects(effects.to_vec()).report(&ops, baseline, &Default::default());
    for stage in [
        Stage::BeforeSchedule,
        Stage::Differ,
        Stage::Final,
        Stage::Offline,
    ] {
        assert!(!judge(ops.as_slice(), &report, stage).fails(), "{stage:?}");
    }
}

fn legs(effects: &[Effects], baseline: &Baseline) -> Result<BTreeSet<Edge>, LifetimeProblem> {
    assert_soft(effects, baseline);
    FactIndex::of(effects, baseline)?.map_or_else(|| Ok(BTreeSet::new()), |facts| facts.legs())
}

fn replay(effects: &[Effects], baseline: &Baseline) -> Result<(), LifetimeProblem> {
    assert_soft(effects, baseline);
    FactIndex::of(effects, baseline)?.map_or(Ok(()), |facts| facts.replay())
}

fn key(name: &str) -> ObjectKey {
    ObjectKey::Module(name.parse().unwrap())
}

fn definition(name: &str, incarnation: Incarnation) -> Version {
    Version {
        object: key(name),
        facet: Facet::Definition,
        incarnation,
    }
}

fn effects(facts: impl IntoIterator<Item = Lifetime>) -> Effects {
    Effects {
        lifetimes: facts.into_iter().collect(),
        ..Default::default()
    }
}

fn operations() -> Operations {
    drops(["app.reader", "app.input"])
}

fn drops<const N: usize>(names: [&str; N]) -> Operations {
    let changes = names.map(|id| {
        PlannedChange::new(Change::Module(ModuleChange::DropModule {
            id: id.parse().unwrap(),
            kind: pbps_model::ModuleKind::View,
        }))
    });
    Operations::of_plan(&changes, ModuleEdits::InPlace)
}

#[test]
fn installation_requires_the_exact_live_version() {
    let input = Version {
        facet: Facet::Shape,
        ..definition("app.input", Incarnation::Final)
    };
    let consumer = definition("app.reader", Incarnation::Final);
    let binding = Binding {
        consumer: consumer.clone(),
        input: input.clone(),
    };
    let install = effects([
        Lifetime::Starts(consumer),
        Lifetime::Needs(input.clone()),
        Lifetime::Binds(binding.clone()),
    ]);
    let start = effects([Lifetime::Starts(input.clone())]);
    let baseline = Baseline::from_keys([input.object.clone()]);
    assert!(replay(&[start.clone(), install.clone()], &baseline).is_ok());
    let backwards = [install, start];
    assert_eq!(
        *replay(&backwards, &baseline).unwrap_err().kind,
        Problem::Missing(input.clone())
    );
    let operations = operations();
    let ops = operations.as_slice();
    let graph = graph(
        ops,
        &backwards,
        &baseline,
        &Default::default(),
        Checks {
            incarnations: false,
            ..Checks::ALL
        },
    );
    assert!(graph.hints.contains(&Edge {
        before: 1,
        after: 0,
        source: Source::Binding,
        because: Because::NeedsVersion(input),
    }));
    assert!(graph.hints.contains(&Edge {
        before: 1,
        after: 0,
        source: Source::Binding,
        because: Because::InstallsBinding(binding),
    }));
    assert_eq!(Schedule::of_graph(&graph, ops).sequence().unwrap(), [1, 0]);
    // The hints chose that order, but they are no obligation: a later stage
    // must not hold them as fences, so the proof records none of them.
    let changes = ["app.reader", "app.input"]
        .map(|id| {
            PlannedChange::new(Change::Module(ModuleChange::DropModule {
                id: id.parse().unwrap(),
                kind: pbps_model::ModuleKind::View,
            }))
        })
        .to_vec();
    let settled = Schedule::of_graph(&graph, ops)
        .settle_raw(ChangeSet { changes })
        .unwrap();
    assert_eq!(settled.sequence, [1, 0]);
    assert!(
        settled.proof.edges().is_empty(),
        "{:?}",
        settled.proof.edges()
    );
}

#[test]
fn a_same_name_replacement_can_stand_before_the_old_input_is_retired() {
    let old = definition("app.reader", Incarnation::Base);
    let new = definition("app.reader", Incarnation::Final);
    let input = definition("app.input", Incarnation::Base);
    let other = definition("app.other", Incarnation::Base);
    let bound = Binding {
        consumer: old.clone(),
        input: input.clone(),
    };
    let baseline = Baseline::from_keys([
        old.object.clone(),
        input.object.clone(),
        other.object.clone(),
    ])
    .with_opening_bindings(
        [(
            old.clone(),
            Ok(BindingRead::Observed([bound.clone()].into())),
        )]
        .into(),
        [&IdsFile::default(); 2],
    );

    let drop_reader = effects([Lifetime::Ends(old)]);
    let install = effects([
        Lifetime::Starts(new.clone()),
        Lifetime::Binds(Binding {
            consumer: new,
            input: other,
        }),
    ]);
    let retire = effects([Lifetime::Ends(input)]);
    assert!(replay(&[drop_reader.clone(), install, retire.clone()], &baseline).is_ok());
    let reversed = [retire, drop_reader];
    let problem = replay(&reversed, &baseline).unwrap_err();
    assert_eq!(*problem.kind, Problem::Held(bound.clone()));
    let edges = legs(&reversed, &baseline).unwrap();
    assert!(edges.contains(&Edge {
        before: 1,
        after: 0,
        source: Source::Binding,
        because: Because::ReleasesBinding(bound),
    }));
}

#[test]
fn checked_empty_absence_unqueried_and_original_failures_remain_distinct() {
    let subject = definition("app.reader", Incarnation::Base);
    let baseline = Baseline::from_keys([subject.object.clone()]);
    let effects = [effects([Lifetime::Ends(subject.clone())])];
    let denied = BindingReadError::Owner(OwnerError::Names {
        name: "app.reader".into(),
        spelling: Spelling::Base,
        why: "the catalog cannot read it".into(),
    });
    for (read, expected) in [
        (Ok(BindingRead::Observed(BTreeSet::new())), None),
        // The baseline holds the subject, so "absent" contradicts it.
        (
            Ok(BindingRead::Absent),
            Some(Problem::Read(
                subject.clone(),
                BindingReadError::Conflicting {
                    subject: Box::new(subject.object.clone()),
                },
            )),
        ),
        (
            Ok(BindingRead::Unqueried),
            Some(Problem::Unqueried(subject.clone())),
        ),
        (
            Err(denied.clone()),
            Some(Problem::Read(subject.clone(), denied)),
        ),
    ] {
        let baseline = baseline
            .clone()
            .with_opening_bindings([(subject.clone(), read)].into(), [&IdsFile::default(); 2]);
        let outcome = |result: Result<(), LifetimeProblem>| result.err().map(|error| *error.kind);
        assert_eq!(outcome(replay(&effects, &baseline)), expected);
        assert_eq!(outcome(legs(&effects, &baseline).map(|_| ())), expected);
    }
}

#[test]
fn a_binding_born_in_the_plan_needs_a_real_release() {
    let consumer = definition("app.reader", Incarnation::Final);
    let input = definition("app.input", Incarnation::Final);
    let binding = Binding {
        consumer: consumer.clone(),
        input: input.clone(),
    };
    let install = effects([
        Lifetime::Starts(consumer.clone()),
        Lifetime::Starts(input.clone()),
        Lifetime::Binds(binding.clone()),
    ]);
    let baseline = Baseline::empty();
    let broken = [install.clone(), effects([Lifetime::Ends(input.clone())])];
    let ops = operations();
    let graph = graph(
        ops.as_slice(),
        &broken,
        &baseline,
        &Default::default(),
        Checks::ALL,
    );
    assert_eq!(
        *graph.binding_problem.as_ref().unwrap().kind,
        Problem::Held(binding.clone())
    );
    // Only the final replay refuses it.
    assert!(
        Schedule::of_graph(&graph, ops.as_slice())
            .sequence()
            .is_ok()
    );
    assert!(verify(ops.as_slice(), &broken, &baseline, &Default::default()).is_empty());
    assert_eq!(
        *replay(&broken, &baseline).unwrap_err().kind,
        Problem::Held(binding.clone())
    );
    let reverse = [
        effects([
            Lifetime::Ends(input.clone()),
            Lifetime::Ends(consumer.clone()),
        ]),
        effects([Lifetime::Unbinds(binding.clone())]),
        install.clone(),
    ];
    let edges = legs(&reverse, &baseline).unwrap();
    for (before, after, because) in [
        (2, 1, Because::BindingBeforeRelease(binding.clone())),
        (1, 0, Because::ReleasesConsumerBinding(binding.clone())),
        (1, 0, Because::ReleasesBinding(binding.clone())),
    ] {
        assert!(edges.contains(&Edge {
            before,
            after,
            source: Source::Binding,
            because
        }));
    }
    assert!(
        replay(
            &[
                install.clone(),
                effects([Lifetime::Unbinds(binding), Lifetime::Ends(input.clone())])
            ],
            &baseline,
        )
        .is_ok()
    );
    assert!(
        replay(
            &[
                install,
                effects([Lifetime::Ends(input), Lifetime::Ends(consumer)])
            ],
            &baseline,
        )
        .is_ok()
    );
}

fn local_versions() -> (IdsFile, Version, Version, Version) {
    let mut ids = IdsFile::default();
    let mut schema = Schema::default();
    let tables: [TableName; 2] = ["app.one".parse().unwrap(), "app.two".parse().unwrap()];
    let columns: [Uid; 2] = ["c_aaaaaa".parse().unwrap(), "c_aaaaab".parse().unwrap()];
    for ((table, uid), column) in tables.iter().zip(["t_aaaaaa", "t_aaaaab"]).zip(&columns) {
        ids.tables.insert(uid.parse().unwrap(), table.clone());
        ids.columns.insert(column.clone(), table.column("input"));
        schema.tables.insert(table.clone(), Default::default());
    }
    let snapshot = Snapshot {
        schema: &schema,
        ids: &ids,
    };
    let owners = PlanOwners::new(PlanNames::of(&[], &ids).unwrap(), &ids, &ids);
    let table = base_table_named(&owners, snapshot, &tables[0])
        .unwrap()
        .unwrap();
    let at_open = |object| Version {
        object,
        facet: Facet::Definition,
        incarnation: Incarnation::Base,
    };
    let reader = at_open(table.part(PartKey::Check("unread".into())));
    let [input, other] = columns.map(|uid| at_open(column_key(&uid)));
    (ids, reader, input, other)
}

/// A partial read by a producer that says a table part's inputs lie on its own
/// table. For any other subject it states no scope.
fn incomplete(subject: &Version) -> BindingReadError {
    let within = if let ObjectKey::Part { table, .. } = &subject.object {
        Some([table.clone()].into())
    } else {
        None
    };
    partial(subject, within)
}

fn partial(subject: &Version, within: Option<BTreeSet<Recorded>>) -> BindingReadError {
    BindingReadError::Incomplete {
        subject: Box::new(subject.object.clone()),
        detail: "the catalog only read part of the definition".into(),
        within,
    }
}

fn recorded_table(ids: &IdsFile, name: &TableName) -> Recorded {
    let schema = Schema {
        tables: [(name.clone(), Default::default())].into(),
        ..Default::default()
    };
    let snapshot = Snapshot {
        schema: &schema,
        ids,
    };
    let owners = PlanOwners::new(PlanNames::of(&[], ids).unwrap(), ids, ids);
    let table = base_table_named(&owners, snapshot, name).unwrap().unwrap();
    let ObjectKey::Table(table) = table.table_key() else {
        unreachable!()
    };
    table
}

#[test]
fn a_same_table_failed_reader_blocks_input_retirement_and_names_the_reader() {
    let (ids, reader, input, _) = local_versions();
    let failure = incomplete(&reader);
    let baseline = Baseline::from_keys([input.object.clone()])
        .with_opening_bindings([(reader.clone(), Err(failure.clone()))].into(), [&ids; 2]);
    let retirement = [effects([Lifetime::Ends(input)])];
    let expected = Problem::Read(reader, failure);
    assert_eq!(*legs(&retirement, &baseline).unwrap_err().kind, expected);
    let refusal = replay(&retirement, &baseline).unwrap_err();
    assert_eq!(*refusal.kind, expected);
    let message = refusal.describe(|_| "drop input".into());
    assert!(
        message.contains("drop input") && message.contains("check unread"),
        "{message}"
    );
    let empty = [Effects::default()];
    assert!(FactIndex::of(&empty, &baseline).unwrap().is_none());
    assert!(replay(&empty, &baseline).is_ok());
}

#[test]
fn an_unread_reader_does_not_block_retirement_on_another_table() {
    let (ids, reader, _, other) = local_versions();
    let retirement = [effects([Lifetime::Ends(other.clone())])];
    let answered = |read: OpeningBindingRead| {
        Baseline::from_keys([other.object.clone()])
            .with_opening_bindings([(reader.clone(), read)].into(), [&ids; 2])
    };
    let scoped = answered(Err(incomplete(&reader)));
    assert!(legs(&retirement, &scoped).unwrap().is_empty());
    assert!(replay(&retirement, &scoped).is_ok());
    // An entry that states no scope may hold anything.
    let unscoped = answered(Ok(BindingRead::Unqueried));
    assert_eq!(
        *replay(&retirement, &unscoped).unwrap_err().kind,
        Problem::Unqueried(reader.clone())
    );
}

#[test]
fn an_unread_reader_blocks_only_its_own_explicit_unbind() {
    let (ids, reader, input, _) = local_versions();
    let ObjectKey::Part { table, .. } = &reader.object else {
        unreachable!()
    };
    let other = Version {
        object: ObjectKey::Part {
            table: table.clone(),
            part: PartKey::Check("readable".into()),
        },
        ..reader.clone()
    };
    let known = Binding {
        consumer: other.clone(),
        input: input.clone(),
    };
    let baseline = Baseline::from_keys([input.object.clone()]).with_opening_bindings(
        [
            (reader.clone(), Ok(BindingRead::Unqueried)),
            (other, Ok(BindingRead::Observed([known.clone()].into()))),
        ]
        .into(),
        [&ids; 2],
    );
    let unbind = [effects([Lifetime::Unbinds(known)])];
    assert!(legs(&unbind, &baseline).is_ok());
    assert!(replay(&unbind, &baseline).is_ok());
    let unread = [effects([Lifetime::Unbinds(Binding {
        consumer: reader.clone(),
        input,
    })])];
    assert_eq!(
        *replay(&unread, &baseline).unwrap_err().kind,
        Problem::Unqueried(reader)
    );
}

/// An observed binding to an input the baseline knows is absent contradicts
/// it. One to an input the baseline cannot place does not: the observation
/// stands, so dropping its consumer is valid.
#[test]
fn an_unknown_opening_input_stands_and_a_known_absence_conflicts() {
    let (ids, reader, ordinary, _) = local_versions();
    let ObjectKey::Part { table, .. } = &reader.object else {
        unreachable!()
    };
    let partition = Version {
        object: ObjectKey::Column(ColumnKey::Partition {
            table: table.clone(),
            column: "input".into(),
        }),
        ..ordinary.clone()
    };
    for (input, unknown) in [(partition, true), (ordinary, false)] {
        let bound = Binding {
            consumer: reader.clone(),
            input,
        };
        let baseline = Baseline::empty().with_opening_bindings(
            [(reader.clone(), Ok(BindingRead::Observed([bound].into())))].into(),
            [&ids; 2],
        );
        let drop_reader = [effects([Lifetime::Ends(reader.clone())])];
        for result in [
            legs(&drop_reader, &baseline).map(|_| ()),
            replay(&drop_reader, &baseline),
        ] {
            if unknown {
                assert!(result.is_ok(), "{result:?}");
            } else {
                assert!(matches!(
                    result.unwrap_err().kind.as_ref(),
                    Problem::Read(_, BindingReadError::Conflicting { .. })
                ));
            }
        }
    }
}

/// A complete observation stands when the baseline cannot establish an input
/// it names: only a step that retires or needs that input refuses, and the
/// refusal names the input. A read the producer reports incomplete with no
/// scope still blocks every retirement.
#[test]
fn a_complete_observation_stands_when_an_input_cannot_be_established() {
    let (ids, reader, sibling, other) = local_versions();
    let ObjectKey::Part { table, .. } = &reader.object else {
        unreachable!()
    };
    let partition = Version {
        object: ObjectKey::Column(ColumnKey::Partition {
            table: table.clone(),
            column: "input".into(),
        }),
        ..reader.clone()
    };
    let answered = |read: OpeningBindingRead| {
        Baseline::from_keys([other.object.clone(), sibling.object.clone()])
            .with_opening_bindings([(reader.clone(), read)].into(), [&ids; 2])
    };
    let observed = answered(Ok(BindingRead::Observed(
        [Binding {
            consumer: reader.clone(),
            input: partition.clone(),
        }]
        .into(),
    )));
    let valid = [
        Lifetime::Starts(definition("app.fresh", Incarnation::Final)),
        Lifetime::Ends(other.clone()),
        Lifetime::Ends(sibling.clone()),
        Lifetime::Binds(Binding {
            consumer: reader.clone(),
            input: other.clone(),
        }),
        Lifetime::Ends(reader.clone()),
    ];
    for fact in valid {
        let plan = [effects([fact.clone()])];
        assert!(legs(&plan, &observed).is_ok(), "{fact:?}");
        assert!(replay(&plan, &observed).is_ok(), "{fact:?}");
    }
    // Negative: the input whose existence is unknown.
    for fact in [
        Lifetime::Ends(partition.clone()),
        Lifetime::Needs(partition.clone()),
    ] {
        let plan = [effects([fact.clone()])];
        assert_eq!(
            *replay(&plan, &observed).unwrap_err().kind,
            Problem::Missing(partition.clone()),
            "{fact:?}"
        );
    }
    // Negative: an unscoped incomplete read may hold anything.
    let reported = answered(Err(partial(&reader, None)));
    let elsewhere = [effects([Lifetime::Ends(other.clone())])];
    assert!(replay(&elsewhere, &reported).is_err());
}

#[test]
fn an_unread_reader_without_a_known_table_blocks_retirement() {
    let (ids, _, input, _) = local_versions();
    let reader = definition("app.unmapped", Incarnation::Base);
    let cause = incomplete(&reader);
    let baseline = Baseline::from_keys([input.object.clone()])
        .with_opening_bindings([(reader.clone(), Err(cause.clone()))].into(), [&ids; 2]);
    let retirement = [effects([Lifetime::Ends(input)])];
    for result in [
        legs(&retirement, &baseline).map(|_| ()),
        replay(&retirement, &baseline),
    ] {
        let problem = result.unwrap_err();
        assert_eq!(*problem.kind, Problem::Read(reader.clone(), cause.clone()));
    }
}

#[test]
fn a_span_hint_leaves_every_by_id_writer_leg() {
    let version = definition("app.input", Incarnation::Final);
    let resource = Resource::Object(version.object.clone(), version.incarnation);
    let values = Resource::Column(version.object.clone());
    let mut end = effects([Lifetime::Ends(version.clone())]);
    let mut start = effects([Lifetime::Starts(version.clone())]);
    for fx in [&mut end, &mut start] {
        fx.rewrites = vec![resource.clone(), values.clone()];
    }
    let ops = operations();
    let graph = graph(
        ops.as_slice(),
        &[end, start],
        &Baseline::empty(),
        &Default::default(),
        Checks::ALL,
    );
    assert!(graph.hints.contains(&Edge {
        before: 1,
        after: 0,
        source: Source::Binding,
        because: Because::VersionSpan(version),
    }));
    for written in [resource, values] {
        assert!(graph.edges.contains(&Edge {
            before: 0,
            after: 1,
            source: Source::Effect,
            because: Because::WriteWrite(written),
        }));
    }
    // The span is no edge: the schedule that meets the circle drops it and
    // keeps the ids.
    assert!(graph.edges.iter().all(|e| e.source != Source::Binding));
    assert_eq!(
        Schedule::of_graph(&graph, ops.as_slice())
            .sequence()
            .unwrap(),
        [0, 1]
    );
}

#[test]
fn one_version_cannot_start_at_two_distinct_steps() {
    let version = definition("app.input", Incarnation::Final);
    let birth = effects([Lifetime::Starts(version.clone())]);
    let steps = [birth.clone(), birth];
    let baseline = Baseline::empty();
    assert_eq!(
        *legs(&steps, &baseline).unwrap_err().kind,
        Problem::Duplicate(0, "start", version.clone()),
    );
    assert_eq!(
        *replay(&steps, &baseline).unwrap_err().kind,
        Problem::AlreadyLive(version)
    );
}

#[test]
fn a_pass_without_opening_evidence_orders_a_standing_unbind_without_judging_it() {
    let consumer = definition("app.reader", Incarnation::Base);
    let input = definition("app.input", Incarnation::Base);
    let binding = Binding {
        consumer: consumer.clone(),
        input: input.clone(),
    };
    // The input's end comes first in the incoming order, the release second.
    let plan = [
        effects([Lifetime::Ends(input.clone())]),
        effects([Lifetime::Unbinds(binding.clone())]),
    ];
    let unread = Baseline::from_keys([consumer.object.clone(), input.object.clone()]);
    assert_eq!(
        legs(&plan, &unread).unwrap(),
        BTreeSet::from([Edge {
            before: 1,
            after: 0,
            source: Source::Binding,
            because: Because::ReleasesBinding(binding.clone()),
        }])
    );
    // The replay says nothing of what may have stood. The leg only orders: no
    // earlier pass refuses the order given.
    assert!(replay(&plan, &unread).is_ok());
    let operations = operations();
    let ops = operations.as_slice();
    assert!(verify(ops, &plan, &unread, &Default::default()).is_empty());
    let graph = graph(ops, &plan, &unread, &Default::default(), Checks::ALL);
    assert_eq!(Schedule::of_graph(&graph, ops).sequence().unwrap(), [1, 0]);

    // Read evidence that the binding is not there still refuses the unbind.
    let read = Baseline::from_keys([consumer.object.clone(), input.object.clone()])
        .with_opening_bindings(
            [(consumer, Ok(BindingRead::Observed(BTreeSet::new())))].into(),
            [&IdsFile::default(), &IdsFile::default()],
        );
    assert_eq!(
        *legs(&plan, &read).unwrap_err().kind,
        Problem::Unbound(binding)
    );
}

#[test]
fn an_absent_read_of_a_held_reader_is_a_conflict_not_a_missing_consumer() {
    let (ids, reader, input, _) = local_versions();
    let retirement = [effects([Lifetime::Ends(input.clone())])];
    // The baseline holds the reader, so "absent" contradicts it.
    let held = Baseline::from_keys([reader.object.clone(), input.object.clone()])
        .with_opening_bindings(
            [(reader.clone(), Ok(BindingRead::Absent))].into(),
            [&ids; 2],
        );
    let conflict = Problem::Read(
        reader.clone(),
        BindingReadError::Conflicting {
            subject: Box::new(reader.object.clone()),
        },
    );
    assert_eq!(*legs(&retirement, &held).unwrap_err().kind, conflict);
    assert_eq!(*replay(&retirement, &held).unwrap_err().kind, conflict);
    // Where the baseline does not hold the reader, "absent" agrees with it.
    let gone = Baseline::from_keys([input.object.clone()])
        .with_opening_bindings([(reader, Ok(BindingRead::Absent))].into(), [&ids; 2]);
    assert!(legs(&retirement, &gone).is_ok());
    assert!(replay(&retirement, &gone).is_ok());
}

#[test]
fn a_retirement_with_no_table_is_blocked_by_any_unread_reader() {
    let (ids, reader, _, _) = local_versions();
    let failure = incomplete(&reader);
    // A module has no table, so the reader's own table cannot rule it out.
    let module = definition("app.input", Incarnation::Base);
    let baseline = Baseline::from_keys([module.object.clone()])
        .with_opening_bindings([(reader.clone(), Err(failure.clone()))].into(), [&ids; 2]);
    let retirement = [effects([Lifetime::Ends(module)])];
    let expected = Problem::Read(reader, failure);
    assert_eq!(*legs(&retirement, &baseline).unwrap_err().kind, expected);
    assert_eq!(*replay(&retirement, &baseline).unwrap_err().kind, expected);
}

#[test]
fn the_default_hook_refuses_to_answer_without_supplied_evidence() {
    use pbps_dialect::Dialect;
    let (ids, reader, _, _) = local_versions();
    let schema = Schema::default();
    let before = Snapshot {
        schema: &schema,
        ids: &ids,
    };
    let owners = PlanOwners::new(PlanNames::of(&[], &ids).unwrap(), &ids, &ids);
    let dialect = pbps_dialect::MinimalDialect;
    assert_eq!(
        dialect.opening_bindings(&[], before, before, &owners, None),
        Err(BindingReadError::NotRead)
    );
    let supplied: pbps_model::operation::OpeningBindings =
        [(reader, Ok(BindingRead::Observed(BTreeSet::new())))].into();
    assert_eq!(
        dialect.opening_bindings(&[], before, before, &owners, Some(&supplied)),
        Ok(supplied)
    );
}

#[test]
fn no_step_can_start_an_opening_version() {
    let opening = definition("app.input", Incarnation::Base);
    let consumer = definition("app.reader", Incarnation::Final);
    // The baseline does not hold the input, so only the start could make it live.
    let plan = [
        effects([Lifetime::Starts(opening.clone())]),
        effects([
            Lifetime::Starts(consumer.clone()),
            Lifetime::Needs(opening.clone()),
        ]),
    ];
    let baseline = Baseline::empty();
    let expected = Problem::OpeningStart(opening.clone());
    assert_eq!(*legs(&plan, &baseline).unwrap_err().kind, expected);
    assert_eq!(*replay(&plan, &baseline).unwrap_err().kind, expected);
    // The same start of the new version is an ordinary birth.
    let born = Version {
        incarnation: Incarnation::Final,
        ..opening
    };
    let plan = [
        effects([Lifetime::Starts(born.clone())]),
        effects([Lifetime::Starts(consumer), Lifetime::Needs(born)]),
    ];
    assert!(legs(&plan, &baseline).is_ok());
    assert!(replay(&plan, &baseline).is_ok());
}

#[test]
fn a_failed_consumer_read_cannot_make_a_standing_binding_new() {
    let (ids, reader, input, _) = local_versions();
    let held = Baseline::from_keys([reader.object.clone(), input.object.clone()]);
    let answered = |read: OpeningBindingRead| {
        held.clone()
            .with_opening_bindings([(reader.clone(), read)].into(), [&ids; 2])
    };
    let outcome = |plan: &[Effects], baseline: &Baseline| {
        [legs(plan, baseline).map(|_| ()), replay(plan, baseline)]
            .map(|result| result.err().map(|problem| *problem.kind))
    };
    let standing = Binding {
        consumer: reader.clone(),
        input: input.clone(),
    };
    let install = [effects([Lifetime::Binds(standing.clone())])];
    let failure = incomplete(&reader);
    for (read, expected) in [
        (
            Err(failure.clone()),
            Some(Problem::Read(reader.clone(), failure.clone())),
        ),
        (
            Ok(BindingRead::Unqueried),
            Some(Problem::Unqueried(reader.clone())),
        ),
        (
            Ok(BindingRead::Observed([standing.clone()].into())),
            Some(Problem::AlreadyBound(standing.clone())),
        ),
        // Only a read that shows no such binding makes it new.
        (Ok(BindingRead::Observed(BTreeSet::new())), None),
    ] {
        assert_eq!(
            outcome(&install, &answered(read)),
            [expected.clone(), expected]
        );
    }
    // The plan's own version is bound to nothing at opening, so the failed
    // read says nothing about binding it or releasing it.
    let new = Version {
        incarnation: Incarnation::Final,
        ..input
    };
    let made = Binding {
        consumer: reader.clone(),
        input: new.clone(),
    };
    let own = [
        effects([Lifetime::Starts(new), Lifetime::Binds(made.clone())]),
        effects([Lifetime::Unbinds(made)]),
    ];
    assert_eq!(outcome(&own, &answered(Err(failure))), [None, None]);
}

#[test]
fn a_lifetime_leg_reverses_object_writers_but_never_value_writers() {
    let version = definition("app.provider", Incarnation::Final);
    let input = definition("app.other", Incarnation::Final);
    let resource = Resource::Object(version.object.clone(), version.incarnation);
    let writer = |facts: Vec<Lifetime>| {
        let mut fx = effects(facts);
        fx.rewrites = vec![resource.clone()];
        fx
    };
    let start = writer(vec![Lifetime::Starts(version.clone())]);
    let read = writer(vec![Lifetime::Needs(version.clone())]);
    let end = writer(vec![Lifetime::Ends(version.clone())]);
    let plain = writer(vec![]);
    let install = writer(vec![Lifetime::Binds(Binding {
        consumer: version.clone(),
        input: input.clone(),
    })]);
    // States a fact and writes nothing of the object.
    let other = effects([Lifetime::Starts(input)]);
    let dialect = Stated {
        steps: vec![
            ("start", start.clone()),
            ("read", read.clone()),
            ("end", end.clone()),
            ("plain", plain.clone()),
            ("install", install.clone()),
            ("other", other.clone()),
        ],
        ..Default::default()
    };
    let finish = |names: [&str; 3]| dialect.finish(&names, Some(&Default::default()));

    // Legs that agree with the ids, or that move only a step which does not
    // write the object, are still ordered.
    for (given, settled) in [
        (["start", "read", "end"], ["start", "read", "end"]),
        (["start", "plain", "end"], ["start", "plain", "end"]),
        (["start", "install", "other"], ["start", "other", "install"]),
    ] {
        assert_eq!(finish(given).unwrap(), views(&settled), "{given:?}");
    }
    // The same writers, each writing a value of the object too. A value write
    // keeps its id order, so a leg against it is refused with its two steps and
    // its reason.
    let valued = Stated {
        steps: dialect
            .steps
            .iter()
            .map(|(name, fx)| {
                let mut fx = fx.clone();
                if !fx.rewrites.is_empty() {
                    fx.rewrites.push(Resource::Column(version.object.clone()));
                }
                (*name, fx)
            })
            .collect(),
        ..Default::default()
    };
    let refusals: [([&str; 3], &[&str]); 3] = [
        (
            ["end", "read", "start"],
            &[
                "step 2.0 (app.start) must run before step 0.0 (app.end) because the first starts",
                "step 2.0 (app.start) must run before step 1.0 (app.read) because the first starts",
                "step 1.0 (app.read) must run before step 0.0 (app.end) because the first reads",
            ],
        ),
        (
            ["end", "plain", "start"],
            &["step 2.0 (app.start) must run before step 0.0 (app.end) because the first starts"],
        ),
        (
            ["install", "start", "other"],
            &[
                "step 1.0 (app.start) must run before step 0.0 (app.install) because the second installs",
            ],
        ),
    ];
    for (given, named) in refusals {
        let error = valued
            .finish(&given, Some(&Default::default()))
            .unwrap_err();
        assert!(matches!(error, FinishError::Cycle(_)), "{error}");
        let message = error.to_string();
        for leg in named {
            assert!(message.contains(leg), "{message}");
        }
    }
    // Where only the object is written, the ids give way to the legs.
    for (given, settled) in [
        (["end", "read", "start"], ["start", "read", "end"]),
        (["end", "plain", "start"], ["plain", "start", "end"]),
        (["install", "start", "other"], ["start", "other", "install"]),
    ] {
        let relaxed = finish(given).unwrap_or_else(|error| panic!("relaxed {given:?}: {error}"));
        assert_eq!(relaxed, views(&settled), "relaxed {given:?}");
    }

    // No earlier pass refuses: the graph keeps every by-id edge, and a
    // schedule drops each leg that closes a circle with them.
    let ops = drops(["app.a", "app.b", "app.c"]);
    let settled = |steps: [&Effects; 3]| {
        let graph = graph(
            ops.as_slice(),
            &steps.map(Clone::clone),
            &Baseline::empty(),
            &Default::default(),
            Checks::ALL,
        );
        let by_id: Vec<(usize, usize)> = graph
            .edges
            .iter()
            .filter(|e| e.because == Because::WriteWrite(resource.clone()))
            .map(|e| (e.before, e.after))
            .collect();
        let schedule = Schedule::of_graph(&graph, ops.as_slice());
        (schedule.sequence().expect("no circle"), by_id)
    };
    let kept = vec![(0, 1), (1, 2)];
    assert_eq!(
        settled([&end, &read, &start]),
        (vec![0, 1, 2], kept.clone())
    );
    assert_eq!(
        settled([&end, &plain, &start]),
        (vec![0, 1, 2], kept.clone())
    );
    // The leg from the third step closes no circle, so it is still followed.
    assert_eq!(
        settled([&install, &start, &other]),
        (vec![2, 0, 1], vec![(0, 1)])
    );
    assert_eq!(settled([&plain, &plain, &plain]), (vec![0, 1, 2], kept));
}

#[test]
fn a_pass_without_evidence_accepts_an_install_and_release_between_standing_endpoints() {
    let consumer = definition("app.reader", Incarnation::Base);
    let input = definition("app.input", Incarnation::Base);
    let binding = Binding {
        consumer: consumer.clone(),
        input: input.clone(),
    };
    let plan = [
        effects([Lifetime::Binds(binding.clone())]),
        effects([Lifetime::Unbinds(binding.clone())]),
    ];
    let unread = Baseline::from_keys([consumer.object.clone(), input.object.clone()]);
    // Which of the two comes first is not known, so no leg orders them.
    assert_eq!(legs(&plan, &unread).unwrap(), BTreeSet::new());
    assert!(replay(&plan, &unread).is_ok());
    let read = |bindings: BTreeSet<Binding>| {
        unread.clone().with_opening_bindings(
            [(consumer.clone(), Ok(BindingRead::Observed(bindings)))].into(),
            [&IdsFile::default(); 2],
        )
    };
    // The final replay accepts it where nothing stood. Where the binding
    // already did, the legs ask for the release first, and this order is
    // refused.
    assert!(replay(&plan, &read(BTreeSet::new())).is_ok());
    let standing = read([binding.clone()].into());
    assert_eq!(
        legs(&plan, &standing).unwrap(),
        BTreeSet::from([Edge {
            before: 1,
            after: 0,
            source: Source::Binding,
            because: Because::ReleasesBeforeReinstall(binding.clone()),
        }])
    );
    let expected = Problem::AlreadyBound(binding);
    assert_eq!(*replay(&plan, &standing).unwrap_err().kind, expected);
    // A binding to a new version cannot have stood, so releasing one that was
    // never installed is refused even without evidence.
    let made = Binding {
        consumer,
        input: Version {
            incarnation: Incarnation::Final,
            ..input
        },
    };
    let release = [effects([Lifetime::Unbinds(made.clone())])];
    let expected = Problem::Unbound(made);
    assert_eq!(*legs(&release, &unread).unwrap_err().kind, expected);
    assert_eq!(*replay(&release, &unread).unwrap_err().kind, expected);
}

#[test]
fn unknown_opening_presence_is_not_absence_before_evidence() {
    let (ids, reader, ordinary, _) = local_versions();
    let ObjectKey::Part { table, .. } = &reader.object else {
        unreachable!()
    };
    // Neither the baseline nor a read can say yet that the column is there.
    let partition = Version {
        object: ObjectKey::Column(ColumnKey::Partition {
            table: table.clone(),
            column: "input".into(),
        }),
        ..ordinary
    };
    let plan = [
        effects([Lifetime::Needs(partition.clone())]),
        effects([Lifetime::Ends(partition.clone())]),
    ];
    let unread = Baseline::empty();
    assert_eq!(
        legs(&plan, &unread).unwrap(),
        BTreeSet::from([Edge {
            before: 0,
            after: 1,
            source: Source::Binding,
            because: Because::ReadsVersion(partition.clone()),
        }])
    );
    assert!(replay(&plan, &unread).is_ok());
    // With the evidence read, and silent about it, the replay fails closed.
    let read = unread
        .clone()
        .with_opening_bindings(Default::default(), [&ids; 2]);
    let missing = Problem::Missing(partition.clone());
    assert_eq!(*legs(&plan, &read).unwrap_err().kind, missing);
    assert_eq!(*replay(&plan, &read).unwrap_err().kind, missing);
    // A new version no step starts is missing in either mode.
    let never = Version {
        incarnation: Incarnation::Final,
        ..partition
    };
    let plan = [effects([Lifetime::Needs(never.clone())])];
    let missing = Problem::Missing(never);
    assert_eq!(*legs(&plan, &unread).unwrap_err().kind, missing);
    assert_eq!(*replay(&plan, &unread).unwrap_err().kind, missing);
}

#[test]
fn an_unread_opening_check_does_not_block_retiring_a_new_shape() {
    let (ids, reader, input, _) = local_versions();
    let failure = incomplete(&reader);
    let baseline = Baseline::from_keys([input.object.clone()])
        .with_opening_bindings([(reader.clone(), Err(failure.clone()))].into(), [&ids; 2]);
    // A new shape of a column on the reader's own table, and a new object
    // with no table at all.
    let column = Version {
        facet: Facet::Shape,
        incarnation: Incarnation::Final,
        ..input.clone()
    };
    for new in [column, definition("app.made", Incarnation::Final)] {
        let plan = [
            effects([Lifetime::Starts(new.clone())]),
            effects([Lifetime::Ends(new)]),
        ];
        assert!(legs(&plan, &baseline).is_ok());
        assert!(replay(&plan, &baseline).is_ok());
    }
    // The opening column may be the input the unread check holds.
    let retirement = [effects([Lifetime::Ends(input)])];
    let expected = Problem::Read(reader, failure);
    assert_eq!(*legs(&retirement, &baseline).unwrap_err().kind, expected);
    assert_eq!(*replay(&retirement, &baseline).unwrap_err().kind, expected);
}

#[test]
fn an_absent_read_of_a_new_version_is_not_a_conflict() {
    let (ids, reader, input, _) = local_versions();
    // The baseline holds the object, and only its opening version stands there.
    let new = Version {
        incarnation: Incarnation::Final,
        ..reader.clone()
    };
    let held = Baseline::from_keys([reader.object.clone(), input.object.clone()]);
    let answered = |subject: &Version, read: OpeningBindingRead| {
        held.clone()
            .with_opening_bindings([(subject.clone(), read)].into(), [&ids; 2])
    };
    let retirement = [effects([Lifetime::Ends(input)])];
    let outcome = |baseline: &Baseline| {
        [
            legs(&retirement, baseline).map(|_| ()),
            replay(&retirement, baseline),
        ]
        .map(|result| result.err().map(|problem| *problem.kind))
    };
    let absent = answered(&new, Ok(BindingRead::Absent));
    assert_eq!(
        absent.opening.as_ref().and_then(|reads| reads.get(&new)),
        Some(&Ok(BindingRead::Absent))
    );
    // Nor can an unread new version hide an opening input.
    for read in [
        Ok(BindingRead::Absent),
        Ok(BindingRead::Unqueried),
        Err(incomplete(&new)),
    ] {
        assert_eq!(outcome(&answered(&new, read)), [None, None]);
    }
    // The opening version is held, so "absent" contradicts the baseline.
    let conflict = Some(Problem::Read(
        reader.clone(),
        BindingReadError::Conflicting {
            subject: Box::new(reader.object.clone()),
        },
    ));
    assert_eq!(
        outcome(&answered(&reader, Ok(BindingRead::Absent))),
        [conflict.clone(), conflict]
    );
}

/// The outcome of retiring `object` while one opening consumer is unread.
fn retired_beside_unread(
    ids: &IdsFile,
    consumer: &Version,
    object: ObjectKey,
) -> [Option<Problem>; 2] {
    let baseline = Baseline::from_keys([object.clone()]).with_opening_bindings(
        [(consumer.clone(), Err(incomplete(consumer)))].into(),
        [ids; 2],
    );
    let plan = [effects([Lifetime::Ends(Version {
        object,
        facet: Facet::Definition,
        incarnation: Incarnation::Base,
    })])];
    [legs(&plan, &baseline).map(|_| ()), replay(&plan, &baseline)]
        .map(|result| result.err().map(|problem| *problem.kind))
}

fn blocked_by(consumer: &Version) -> [Option<Problem>; 2] {
    let problem = Problem::Read(consumer.clone(), incomplete(consumer));
    [Some(problem.clone()), Some(problem)]
}

fn not_null(column: &Version) -> ObjectKey {
    let ObjectKey::Column(key) = &column.object else {
        unreachable!()
    };
    ObjectKey::NotNull(key.clone())
}

#[test]
fn an_unread_check_on_one_table_does_not_block_a_not_null_retirement_on_another() {
    let (ids, reader, input, other) = local_versions();
    assert_eq!(
        retired_beside_unread(&ids, &reader, not_null(&other)),
        [None, None]
    );
    assert_eq!(
        retired_beside_unread(&ids, &reader, not_null(&input)),
        blocked_by(&reader)
    );
}

#[test]
fn every_key_that_names_a_table_is_judged_by_that_tables_reads() {
    let (ids, reader, _, _) = local_versions();
    let granted = |target| ObjectKey::Grant {
        grantee: Grantee::Public,
        target,
    };
    let keys = |name: &str| {
        let name: TableName = name.parse().unwrap();
        let table = recorded_table(&ids, &name);
        [
            ObjectKey::Row {
                table: table.clone(),
                key: "1".into(),
            },
            ObjectKey::Rows {
                table: table.clone(),
                side: RowSide::Held,
            },
            ObjectKey::ColumnOrder(table.clone()),
            ObjectKey::NotNull(ColumnKey::Partition {
                table,
                column: "input".into(),
            }),
            granted(GrantTarget::Object(name.clone())),
            granted(GrantTarget::Sequence(name.column("input"))),
        ]
    };
    for object in keys("app.two") {
        assert_eq!(
            retired_beside_unread(&ids, &reader, object.clone()),
            [None, None],
            "{object:?}"
        );
    }
    for object in keys("app.one") {
        assert_eq!(
            retired_beside_unread(&ids, &reader, object.clone()),
            blocked_by(&reader),
            "{object:?}"
        );
    }
    // A permission on no table stays unknown, so any unread read blocks it.
    for target in [
        GrantTarget::Schema("app".into()),
        GrantTarget::Object("app.view".parse().unwrap()),
    ] {
        assert_eq!(
            retired_beside_unread(&ids, &reader, granted(target)),
            blocked_by(&reader)
        );
    }
}

#[test]
fn a_standing_binding_can_be_released_and_restored() {
    let consumer = definition("app.reader", Incarnation::Base);
    let input = definition("app.input", Incarnation::Base);
    let b = Binding {
        consumer: consumer.clone(),
        input: input.clone(),
    };
    let unread = Baseline::from_keys([consumer.object.clone(), input.object.clone()]);
    let read = |bindings: BTreeSet<Binding>| {
        unread.clone().with_opening_bindings(
            [(consumer.clone(), Ok(BindingRead::Observed(bindings)))].into(),
            [&IdsFile::default(); 2],
        )
    };
    let standing = read([b.clone()].into());
    let never = read(BTreeSet::new());
    let edge = |before, after, because| Edge {
        before,
        after,
        source: Source::Binding,
        because,
    };
    let refusal = |result: Result<(), LifetimeProblem>| {
        let problem = result.unwrap_err();
        (problem.at, *problem.kind)
    };
    let release = || effects([Lifetime::Unbinds(b.clone())]);
    let install = || effects([Lifetime::Binds(b.clone())]);
    let end_consumer = || effects([Lifetime::Ends(consumer.clone())]);
    let end_input = || effects([Lifetime::Ends(input.clone())]);

    let restore = [release(), install()];
    assert_eq!(
        legs(&restore, &standing).unwrap(),
        BTreeSet::from([edge(0, 1, Because::ReleasesBeforeReinstall(b.clone()))])
    );
    assert!(replay(&restore, &standing).is_ok());

    // Installed again, it holds its input again, until its consumer ends.
    let held = [release(), install(), end_input()];
    let expected = (2, Problem::Held(b.clone()));
    assert_eq!(refusal(legs(&held, &standing).map(|_| ())), expected);
    assert_eq!(refusal(replay(&held, &standing)), expected);
    let retired = [release(), install(), end_consumer(), end_input()];
    assert_eq!(
        legs(&retired, &standing).unwrap(),
        BTreeSet::from([
            edge(0, 1, Because::ReleasesBeforeReinstall(b.clone())),
            edge(0, 2, Because::ReleasesConsumerBinding(b.clone())),
            edge(1, 2, Because::BindingBeforeRelease(b.clone())),
            edge(2, 3, Because::ReleasesBinding(b.clone())),
        ])
    );
    assert!(replay(&retired, &standing).is_ok());

    // One step cannot do both.
    let both = [effects([
        Lifetime::Unbinds(b.clone()),
        Lifetime::Binds(b.clone()),
    ])];
    let expected = (0, Problem::AlreadyBound(b.clone()));
    assert_eq!(refusal(legs(&both, &standing).map(|_| ())), expected);
    assert_eq!(refusal(replay(&both, &standing)), expected);

    // A binding that never stood has to be installed before it is released.
    assert_eq!(
        legs(&restore, &never).unwrap(),
        BTreeSet::from([edge(1, 0, Because::BindingBeforeRelease(b.clone()))])
    );
    assert_eq!(
        refusal(replay(&restore, &never)),
        (0, Problem::Unbound(b.clone()))
    );
}

#[test]
fn a_pass_without_evidence_forces_no_order_between_a_release_and_an_install() {
    let consumer = definition("app.reader", Incarnation::Base);
    let input = definition("app.input", Incarnation::Base);
    let b = Binding {
        consumer: consumer.clone(),
        input: input.clone(),
    };
    let unread = Baseline::from_keys([consumer.object.clone(), input.object.clone()]);
    let edge = |before, after, because| Edge {
        before,
        after,
        source: Source::Binding,
        because,
    };
    let release = || effects([Lifetime::Unbinds(b.clone())]);
    let install = || effects([Lifetime::Binds(b.clone())]);
    let end_consumer = effects([Lifetime::Ends(consumer.clone())]);
    let end_input = effects([Lifetime::Ends(input.clone())]);

    // Only what either opening answer implies: both come before the ends.
    let plan = [release(), install(), end_consumer, end_input.clone()];
    assert_eq!(
        legs(&plan, &unread).unwrap(),
        BTreeSet::from([
            edge(0, 2, Because::ReleasesConsumerBinding(b.clone())),
            edge(1, 2, Because::BindingBeforeRelease(b.clone())),
            edge(0, 3, Because::ReleasesBinding(b.clone())),
            edge(1, 3, Because::ReadsVersion(input)),
        ])
    );
    assert!(replay(&plan, &unread).is_ok());
    // A binding that never stood can be installed, released and its input
    // retired while the consumer stays, so no refusal for that yet.
    let plan = [install(), release(), end_input.clone()];
    assert!(legs(&plan, &unread).is_ok());
    assert!(replay(&plan, &unread).is_ok());
    // No opening answer lets one step do both, nor an install without a
    // release outlive its input.
    let both = [effects([
        Lifetime::Unbinds(b.clone()),
        Lifetime::Binds(b.clone()),
    ])];
    assert_eq!(
        *legs(&both, &unread).unwrap_err().kind,
        Problem::Unbound(b.clone())
    );
    let plan = [install(), end_input];
    assert_eq!(*legs(&plan, &unread).unwrap_err().kind, Problem::Held(b));
}

#[test]
fn no_pass_before_the_final_replay_refuses_a_lifetime_fact() {
    let (ids, reader, input, _) = local_versions();
    let made = |name| definition(name, Incarnation::Final);
    let (consumer, provider) = (made("app.reader"), made("app.input"));
    let binding = Binding {
        consumer: consumer.clone(),
        input: provider.clone(),
    };
    let standing = Binding {
        consumer: reader.clone(),
        input: input.clone(),
    };
    let held = Baseline::from_keys([reader.object.clone(), input.object.clone()]);
    let answered = |read: OpeningBindingRead| {
        held.clone()
            .with_opening_bindings([(reader.clone(), read)].into(), [&ids; 2])
    };
    let start = |v: &Version| effects([Lifetime::Starts(v.clone())]);
    // Each plan is one the final replay refuses.
    let refused = [
        (
            vec![
                effects([
                    Lifetime::Starts(consumer.clone()),
                    Lifetime::Starts(provider.clone()),
                    Lifetime::Binds(binding.clone()),
                ]),
                effects([Lifetime::Ends(provider.clone())]),
            ],
            Baseline::empty(),
        ),
        (vec![start(&provider), start(&provider)], Baseline::empty()),
        (vec![start(&input)], Baseline::empty()),
        (
            vec![
                effects([Lifetime::Needs(provider.clone())]),
                start(&provider),
            ],
            Baseline::empty(),
        ),
        (
            vec![effects([Lifetime::Unbinds(binding.clone())])],
            Baseline::empty(),
        ),
        (
            vec![
                effects([Lifetime::Binds(standing.clone())]),
                effects([Lifetime::Unbinds(standing.clone())]),
            ],
            answered(Ok(BindingRead::Observed([standing.clone()].into()))),
        ),
        (
            vec![effects([Lifetime::Ends(input.clone())])],
            answered(Ok(BindingRead::Unqueried)),
        ),
        (
            vec![effects([Lifetime::Needs(reader.clone())])],
            answered(Ok(BindingRead::Absent)),
        ),
    ];
    for (plan, baseline) in refused {
        assert_soft(&plan, &baseline);
        assert!(replay(&plan, &baseline).is_err(), "{plan:?}");
    }
}

#[test]
fn an_unread_consumer_blocks_only_the_tables_its_scope_names() {
    let (ids, check, _, _) = local_versions();
    let [child, parent] =
        ["app.one", "app.two"].map(|name| recorded_table(&ids, &name.parse().unwrap()));
    let part = |table: &Recorded, part| Version {
        object: ObjectKey::Part {
            table: table.clone(),
            part,
        },
        ..check.clone()
    };
    let key = part(&parent, PartKey::PrimaryKey);
    let foreign = part(&child, PartKey::ForeignKey("fk".into()));
    let module = definition("app.input", Incarnation::Base);
    let retired = |input: &Version, within: Option<BTreeSet<Recorded>>| {
        let baseline = Baseline::from_keys([input.object.clone()]).with_opening_bindings(
            [(foreign.clone(), Err(partial(&foreign, within)))].into(),
            [&ids; 2],
        );
        replay(&[effects([Lifetime::Ends(input.clone())])], &baseline).is_ok()
    };
    // A foreign key holds a key on another table, so its own table says
    // nothing: with no scope it blocks, and so it does with the parent named.
    assert!(!retired(&key, None));
    assert!(!retired(&key, Some([parent.clone()].into())));
    assert!(retired(&key, Some([child.clone()].into())));
    // A scope names tables, so it cannot clear a version that lies on none.
    assert!(!retired(&module, Some([child].into())));
}

#[test]
fn a_conflicting_presence_read_cannot_prove_a_point_read() {
    let input = definition("app.input", Incarnation::Base);
    let held = Baseline::from_keys([input.object.clone()]);
    let answered = |read| {
        held.clone()
            .with_opening_bindings([(input.clone(), Ok(read))].into(), [&IdsFile::default(); 2])
    };
    let conflict = Problem::Read(
        input.clone(),
        BindingReadError::Conflicting {
            subject: Box::new(input.object.clone()),
        },
    );
    let consumer = definition("app.reader", Incarnation::Final);
    let needs = [effects([Lifetime::Needs(input.clone())])];
    let binds = [effects([
        Lifetime::Starts(consumer.clone()),
        Lifetime::Binds(Binding {
            consumer,
            input: input.clone(),
        }),
    ])];
    for plan in [&needs[..], &binds[..]] {
        let refused = replay(plan, &answered(BindingRead::Absent)).unwrap_err();
        assert_eq!(*refused.kind, conflict);
        assert!(replay(plan, &answered(BindingRead::Observed(BTreeSet::new()))).is_ok());
    }
}

#[test]
fn a_release_and_install_read_reorder_object_writers_but_never_value_writers() {
    let consumer = definition("app.reader", Incarnation::Base);
    let input = definition("app.input", Incarnation::Base);
    let b = Binding {
        consumer: consumer.clone(),
        input: input.clone(),
    };
    let baseline = Baseline::from_keys([consumer.object.clone(), input.object.clone()]);
    let object = Resource::Object(consumer.object.clone(), Incarnation::Base);
    let values = Resource::Column(consumer.object.clone());
    let ops = operations();
    // The by-id edges kept between two writers of the object and of values.
    let kept = |facts: [Vec<Lifetime>; 2]| {
        let steps = facts.map(|facts| {
            let mut fx = effects(facts);
            fx.rewrites = vec![object.clone(), values.clone()];
            fx
        });
        let graph = graph(
            ops.as_slice(),
            &steps,
            &baseline,
            &Default::default(),
            Checks::ALL,
        );
        [&object, &values].map(|resource| {
            graph
                .edges
                .iter()
                .any(|e| e.because == Because::WriteWrite(resource.clone()))
        })
    };
    // No read says which runs first, and the ids still order the two.
    let transitions = [
        vec![Lifetime::Binds(b.clone())],
        vec![Lifetime::Unbinds(b.clone())],
    ];
    assert_eq!(kept(transitions), [true, true]);
    assert_eq!(kept([vec![], vec![]]), [true, true]);

    let writers = |written: &[Resource]| {
        let writer = |fact: Lifetime| {
            let mut fx = effects([fact]);
            fx.rewrites = written.to_vec();
            fx
        };
        Stated {
            steps: vec![
                ("install", writer(Lifetime::Binds(b.clone()))),
                ("release", writer(Lifetime::Unbinds(b.clone()))),
            ],
            ..Default::default()
        }
    };
    let dialect = writers(std::slice::from_ref(&object));
    let valued = writers(&[object.clone(), values.clone()]);
    let finish_as = |dialect: &Stated, names: [&str; 2], stands: bool| {
        let read = BindingRead::Observed(stands.then(|| b.clone()).into_iter().collect());
        dialect.finish(&names, Some(&[(consumer.clone(), Ok(read))].into()))
    };
    let finish = |names, stands| finish_as(&dialect, names, stands);
    // The read orders the two. A standing binding is released first, and a new
    // one installed first.
    for (given, stands) in [
        (["release", "install"], true),
        (["install", "release"], false),
    ] {
        assert_eq!(finish(given, stands).unwrap(), views(&given));
    }
    // A writer of a value too keeps its id order, and the leg against it is
    // refused by name.
    for (given, stands, named) in [
        (
            ["install", "release"],
            true,
            "step 1.0 (app.release) must run before step 0.0 (app.install) because the first releases the binding",
        ),
        (
            ["release", "install"],
            false,
            "step 1.0 (app.install) must run before step 0.0 (app.release) because the first installs the binding",
        ),
    ] {
        let error = finish_as(&valued, given, stands).unwrap_err();
        assert!(matches!(error, FinishError::Cycle(_)), "{error}");
        assert!(error.to_string().contains(named), "{error}");
    }
    // Where only the object is written, the ids give way to the read.
    for (given, stands) in [
        (["install", "release"], true),
        (["release", "install"], false),
    ] {
        let relaxed =
            finish(given, stands).unwrap_or_else(|error| panic!("relaxed {given:?}: {error}"));
        assert_eq!(relaxed, views(&[given[1], given[0]]), "relaxed {given:?}");
    }
}

#[test]
fn a_hint_never_turns_a_kept_order_into_a_refusal() {
    let ops = operations();
    let version = definition("app.input", Incarnation::Final);
    let graph = Graph {
        hints: [Edge {
            before: 1,
            after: 0,
            source: Source::Binding,
            because: Because::VersionSpan(version),
        }]
        .into(),
        ..Default::default()
    };
    let schedule = Schedule::of_graph(&graph, ops.as_slice());
    assert_eq!(schedule.sequence().unwrap(), [1, 0]);
    let mut kept = schedule.clone();
    kept.keep(0, 1, "the stage keeps these two".into());
    assert_eq!(kept.sequence().unwrap(), [0, 1]);
    // A constraint is not a hint: against the kept order it still refuses.
    kept.edge(
        1,
        0,
        Source::Effect,
        pbps_model::resolver::OrderReason::Structural,
    );
    assert!(matches!(
        kept.sequence(),
        Err(super::super::Refusal::Kept(_))
    ));
}
