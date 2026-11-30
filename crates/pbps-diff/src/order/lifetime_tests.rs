use pbps_model::operation::{
    ModuleEdits, Operations, OwnerError, PlanOwners, Snapshot, Spelling, base_table_named,
    column_key,
};
use pbps_model::plan_names::PlanNames;
use pbps_model::{Change, IdsFile, ModuleChange, PlannedChange, Schema, TableName, Uid};

use super::super::{Checks, Schedule, graph, verify};
use super::*;

fn legs(effects: &[Effects], baseline: &Baseline) -> Result<BTreeSet<Edge>, LifetimeProblem> {
    FactIndex::of(effects, baseline)?.map_or_else(|| Ok(BTreeSet::new()), |facts| facts.legs())
}

fn replay(effects: &[Effects], baseline: &Baseline) -> Result<(), LifetimeProblem> {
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
    let changes = ["app.reader", "app.input"].map(|id| {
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
    assert!(graph.edges.contains(&Edge {
        before: 1,
        after: 0,
        source: Source::Binding,
        because: Because::NeedsVersion(input),
    }));
    assert!(graph.edges.contains(&Edge {
        before: 1,
        after: 0,
        source: Source::Binding,
        because: Because::InstallsBinding(binding),
    }));
    assert_eq!(Schedule::of_graph(&graph, ops).sequence().unwrap(), [1, 0]);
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
    assert!(matches!(
        Schedule::of_graph(&graph, ops.as_slice()).sequence(),
        Err(super::super::Refusal::Unmet(_))
    ));
    assert!(matches!(
        verify(ops.as_slice(), &broken, &baseline, &Default::default()).as_slice(),
        [super::super::Violation::Lifetime(_)]
    ));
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

fn incomplete(subject: &Version) -> BindingReadError {
    BindingReadError::Incomplete {
        subject: Box::new(subject.object.clone()),
        detail: "the catalog only read part of the definition".into(),
    }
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
    for read in [Err(incomplete(&reader)), Ok(BindingRead::Unqueried)] {
        let baseline = Baseline::from_keys([other.object.clone()])
            .with_opening_bindings([(reader.clone(), read)].into(), [&ids; 2]);
        assert!(legs(&retirement, &baseline).unwrap().is_empty());
        assert!(replay(&retirement, &baseline).is_ok());
    }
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

#[test]
fn an_unknown_opening_input_is_incomplete_and_a_known_absence_conflicts() {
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
            let problem = result.unwrap_err();
            if unknown {
                assert!(matches!(
                    problem.kind.as_ref(),
                    Problem::Read(_, BindingReadError::Incomplete { .. })
                ));
            } else {
                assert!(matches!(
                    problem.kind.as_ref(),
                    Problem::Read(_, BindingReadError::Conflicting { .. })
                ));
            }
        }
    }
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
fn an_exact_span_replaces_only_its_own_by_id_writer_leg() {
    use pbps_model::operation::Resource;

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
    assert!(graph.edges.contains(&Edge {
        before: 1,
        after: 0,
        source: Source::Binding,
        because: Because::VersionSpan(version),
    }));
    assert!(
        !graph
            .edges
            .iter()
            .any(|e| e.because == Because::WriteWrite(resource.clone()))
    );
    assert!(graph.edges.contains(&Edge {
        before: 0,
        after: 1,
        source: Source::Effect,
        because: Because::WriteWrite(values),
    }));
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
fn a_pass_without_opening_evidence_takes_an_opening_unbind_at_its_word() {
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
        dialect.opening_bindings(&[], before, &owners, None),
        Err(BindingReadError::NotRead)
    );
    let supplied: pbps_model::operation::OpeningBindings =
        [(reader, Ok(BindingRead::Observed(BTreeSet::new())))].into();
    assert_eq!(
        dialect.opening_bindings(&[], before, &owners, Some(&supplied)),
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
