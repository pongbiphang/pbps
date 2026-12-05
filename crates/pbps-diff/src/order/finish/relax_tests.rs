use pbps_model::operation::{
    Binding, BindingRead, Effects, Facet, ForeignKeyBinding, Grantee, Incarnation, Lifetime,
    ModuleEdits, ObjectKey, Operations, PlanOwners, Recorded, Requirement, Resource, RowSide,
    Snapshot, Version, base_table_named,
    symbolic::{Clause, Fact},
};
use pbps_model::plan_names::PlanNames;
use pbps_model::resolver::OrderReason;
use pbps_model::{ChangeSet, GrantTarget, IdsFile, ModuleDeps, RowKey, Schema, TableName};

use super::super::tests::{Stated, views};
use super::super::{FinishedPlan, Stage};
use super::*;
use crate::order::edges::graph;

fn module(name: &str) -> ObjectKey {
    ObjectKey::Module(name.parse().unwrap())
}

fn version(object: &ObjectKey, incarnation: Incarnation) -> Version {
    Version {
        object: object.clone(),
        facet: Facet::Definition,
        incarnation,
    }
}

/// Naming an object in a fact is what lets its writers' ids give way.
fn names(object: &ObjectKey) -> Lifetime {
    Lifetime::Starts(Version {
        facet: Facet::Shape,
        ..version(object, Incarnation::Final)
    })
}

fn stating(facts: impl IntoIterator<Item = Lifetime>) -> Effects {
    Effects {
        lifetimes: facts.into_iter().collect(),
        ..Default::default()
    }
}

fn writes(object: &ObjectKey, facts: impl IntoIterator<Item = Lifetime>) -> Effects {
    Effects {
        rewrites: vec![Resource::Object(object.clone(), Incarnation::Final)],
        ..stating(facts)
    }
}

fn ends(objects: &[&ObjectKey]) -> Effects {
    Effects {
        removes: objects
            .iter()
            .map(|&object| Resource::Object(object.clone(), Incarnation::Base))
            .collect(),
        ..Default::default()
    }
}

fn stated(steps: Vec<(&'static str, Effects)>) -> Stated {
    Stated {
        steps,
        ..Default::default()
    }
}

fn behind(
    dialect: &Stated,
    given: &[&str],
    fences: &[Fence],
) -> Result<FinishedPlan<Stated>, FinishError> {
    dialect.finish_behind(given, Some(&Default::default()), fences)
}

fn finish(dialect: &Stated, given: &[&str]) -> Result<ChangeSet, FinishError> {
    dialect.finish(given, Some(&Default::default()))
}

fn resolver(before: usize, after: usize) -> Fence {
    Fence::Leg {
        name: "the resolver's retained order",
        before,
        after,
        reason: OrderReason::Binding,
    }
}

fn refused_circle(result: Result<ChangeSet, FinishError>) -> String {
    let error = result.expect_err("no order satisfies these steps");
    assert!(matches!(error, FinishError::Cycle(_)), "{error}");
    error.to_string()
}

fn table(uid: &str) -> Recorded {
    let name: TableName = "app.one".parse().unwrap();
    let mut ids = IdsFile::default();
    ids.tables.insert(uid.parse().unwrap(), name.clone());
    let schema = Schema {
        tables: [(name.clone(), Default::default())].into(),
        ..Default::default()
    };
    let snapshot = Snapshot {
        schema: &schema,
        ids: &ids,
    };
    let owners = PlanOwners::new(PlanNames::of(&[], &ids).unwrap(), &ids, &ids);
    let found = base_table_named(&owners, snapshot, &name).unwrap().unwrap();
    let ObjectKey::Table(recorded) = found.table_key() else {
        unreachable!()
    };
    recorded
}

/// `start` makes a version `end` ends, `plain` states nothing, and all three
/// write the object.
fn three_writers(written: &ObjectKey) -> Vec<(&'static str, Effects)> {
    let made = version(&module("app.provider"), Incarnation::Final);
    vec![
        ("end", writes(written, [Lifetime::Ends(made.clone())])),
        ("plain", writes(written, [])),
        ("start", writes(written, [Lifetime::Starts(made)])),
    ]
}

#[test]
fn three_writers_follow_legs_against_their_ids() {
    let given = ["end", "plain", "start"];
    let named = stated(three_writers(&module("app.provider")));
    // `start, end, plain` replays too: the fewest changes in id order wins.
    assert_eq!(
        finish(&named, &given).unwrap(),
        views(&["plain", "start", "end"])
    );
    // No fact names what these write, so their ids stand.
    let unnamed = stated(three_writers(&module("app.unnamed")));
    refused_circle(finish(&unnamed, &given));
}

#[test]
fn a_standing_binding_is_released_then_reinstalled_against_the_ids() {
    let binding = Binding {
        consumer: version(&module("app.reader"), Incarnation::Base),
        input: version(&module("app.input"), Incarnation::Base),
    };
    let opening = [(
        binding.consumer.clone(),
        Ok(BindingRead::Observed([binding.clone()].into())),
    )]
    .into();
    let dialect = |written: &ObjectKey| {
        let writer = |fact| Effects {
            rewrites: vec![Resource::Object(written.clone(), Incarnation::Base)],
            ..stating([fact])
        };
        stated(vec![
            ("install", writer(Lifetime::Binds(binding.clone()))),
            ("release", writer(Lifetime::Unbinds(binding.clone()))),
        ])
    };
    let consumer = dialect(&binding.consumer.object);
    let done = consumer.finish(&["install", "release"], Some(&opening));
    assert_eq!(done.unwrap(), views(&["release", "install"]));
    // The search judges every candidate by the one read.
    assert_eq!(consumer.reads.load(std::sync::atomic::Ordering::Relaxed), 1);
    let other = dialect(&module("app.unnamed"));
    refused_circle(other.finish(&["install", "release"], Some(&opening)));
}

#[test]
fn column_order_never_relaxes() {
    let owner = table("t_aaaaaa");
    // Both steps write `resource`, and a lifetime leg asks for them backwards.
    let result = |resource: Resource| {
        let made = version(resource.key(), Incarnation::Final);
        let writer = |fact| Effects {
            rewrites: vec![resource.clone()],
            ..stating([fact])
        };
        let dialect = stated(vec![
            ("first", writer(Lifetime::Needs(made.clone()))),
            ("second", writer(Lifetime::Starts(made))),
        ]);
        finish(&dialect, &["first", "second"])
    };
    let object = |key| Resource::Object(key, Incarnation::Final);
    for kept in [
        object(ObjectKey::ColumnOrder(owner.clone())),
        object(ObjectKey::Row {
            table: owner.clone(),
            key: RowKey("1".into()),
        }),
        object(ObjectKey::Rows {
            table: owner.clone(),
            side: RowSide::Written,
        }),
        Resource::Column(ObjectKey::Table(owner.clone())),
    ] {
        refused_circle(result(kept));
    }
    assert_eq!(
        result(object(ObjectKey::Table(owner))).unwrap(),
        views(&["second", "first"])
    );
}

#[test]
fn a_resolver_leg_closes_the_cycle_and_the_writer_order_gives_way() {
    let object = module("app.provider");
    let made = version(&object, Incarnation::Final);
    let dialect = stated(vec![
        ("a", writes(&object, [])),
        ("b", writes(&object, [Lifetime::Starts(made.clone())])),
        ("c", writes(&object, [Lifetime::Needs(made)])),
    ]);
    let given = ["a", "b", "c"];
    let done = behind(&dialect, &given, &[resolver(2, 0)]).unwrap();
    assert_eq!(done.changes(), &views(&["b", "c", "a"]));
    // A fence that repeats a writer pair keeps it: nothing crosses a fence.
    let error = behind(&dialect, &given, &[resolver(2, 0), resolver(0, 1)])
        .err()
        .expect("the fences keep `a` first");
    assert!(matches!(error, FinishError::FenceBlocked { .. }), "{error}");
}

#[test]
fn a_baseline_reader_precedes_every_remover_of_a_relaxed_order() {
    let input = module("app.input");
    let made = version(&input, Incarnation::Final);
    let steps = |reader_waits: bool| {
        let mut a = ends(&[&input]);
        a.lifetimes.push(Lifetime::Needs(made.clone()));
        let mut b = ends(&[&input]);
        b.lifetimes.push(Lifetime::Starts(made.clone()));
        let mut r = Effects {
            requires: vec![Requirement::Is(input.clone(), Incarnation::Base)],
            ..Default::default()
        };
        if reader_waits {
            r.lifetimes.push(Lifetime::Needs(made.clone()));
        }
        stated(vec![("a", a), ("b", b), ("r", r)])
    };
    // The legs put `b` first, so the reader may not wait for `a` alone.
    assert_eq!(
        finish(&steps(false), &["a", "b", "r"]).unwrap(),
        views(&["r", "b", "a"])
    );
    // A reader that needs what a remover makes has no place before it.
    refused_circle(finish(&steps(true), &["a", "b", "r"]));
}

/// `a` and `b` each end `app.input` as it stands, and `c` needs it gone while a
/// leg asks for `c` before `a`. A `ReleaseGap` also takes `d`, which makes it
/// again.
fn two_removers(needs: &Requirement) -> Vec<(&'static str, Effects)> {
    let input = needs.key().clone();
    let provider = version(&module("app.provider"), Incarnation::Final);
    let mut a = ends(&[&input]);
    a.lifetimes.push(Lifetime::Needs(provider.clone()));
    let mut c = stating([names(&input), Lifetime::Starts(provider)]);
    c.requires.push(needs.clone());
    let mut steps = vec![("a", a), ("b", ends(&[&input])), ("c", c)];
    if matches!(needs, Requirement::ReleaseGap(_)) {
        let again = Effects {
            creates: vec![Resource::Object(input, Incarnation::Final)],
            ..Default::default()
        };
        steps.push(("d", again));
    }
    steps
}

#[test]
fn another_remover_answers_an_absence_requirement() {
    let input = module("app.input");
    for needs in [
        Requirement::Absent(input.clone()),
        Requirement::NotBoundTo {
            surface: input.clone(),
            target: table("t_aaaaaa"),
        },
        Requirement::ReleaseGap(input.clone()),
    ] {
        let again = matches!(needs, Requirement::ReleaseGap(_));
        let order = |first: [&'static str; 3]| {
            let mut order = first.to_vec();
            order.extend(again.then_some("d"));
            order
        };
        let given = order(["a", "b", "c"]);
        let done = finish(&stated(two_removers(&needs)), &given);
        assert_eq!(done.unwrap(), views(&order(["b", "c", "a"])), "{needs:?}");

        // With no second remover the requirement keeps the first.
        let mut alone = two_removers(&needs);
        alone[1].1 = Effects::default();
        refused_circle(finish(&stated(alone), &given));

        // With no lifetime fact the lowest id is simply required.
        let mut silent = two_removers(&needs);
        silent.iter_mut().for_each(|step| step.1.lifetimes.clear());
        let silent = finish(&stated(silent), &order(["c", "a", "b"]));
        assert_eq!(silent.unwrap(), views(&order(["a", "c", "b"])), "{needs:?}");
    }
}

#[test]
fn requirements_with_the_same_remover_choices_give_way_together() {
    // Nine `NotBoundTo` requirements on one surface, with targets neither
    // remover states, have the same choices. Changing any proper subset of
    // them leaves `a` ahead of `c`, so they change as one item: otherwise the
    // subsets spend the budget before the one order that works.
    let input = module("app.input");
    let mut steps = two_removers(&Requirement::Absent(input.clone()));
    steps[2].1.requires = "abcdefghj"
        .chars()
        .map(|last| Requirement::NotBoundTo {
            surface: input.clone(),
            target: table(&format!("t_aaaaa{last}")),
        })
        .collect();
    assert_eq!(
        finish(&stated(steps.clone()), &["a", "b", "c"]).unwrap(),
        views(&["b", "c", "a"])
    );
    // With no second remover the requirements keep the first.
    steps[1].1 = Effects::default();
    refused_circle(finish(&stated(steps), &["a", "b", "c"]));
}

#[test]
fn a_release_gap_opens_behind_a_remover_the_legs_put_first() {
    // `a` ends and makes `app.input` again, `b` only ends it, and `c` needs it
    // released in between. A leg puts `b` before `a`, so only `b` can open
    // the gap, and `c` runs before `a` restores it.
    let input = module("app.input");
    let provider = version(&module("app.provider"), Incarnation::Final);
    let steps = |gap: bool, later: bool| {
        let mut a = ends(&[&input]);
        a.creates
            .push(Resource::Object(input.clone(), Incarnation::Final));
        a.lifetimes.push(Lifetime::Needs(provider.clone()));
        let mut b = ends(&[&input]);
        if gap {
            b.lifetimes.push(Lifetime::Starts(provider.clone()));
        }
        let mut c = stating([names(&input)]);
        c.requires.push(Requirement::ReleaseGap(input.clone()));
        let mut steps = vec![("a", a), ("b", b), ("c", c)];
        // Another step that makes the object later does not let `a` open the
        // gap: `a` still restores it at once.
        if later {
            let d = Effects {
                creates: vec![Resource::Object(input.clone(), Incarnation::Final)],
                ..Default::default()
            };
            steps.push(("d", d));
        }
        steps
    };
    let done = finish(&stated(steps(true, false)), &["a", "b", "c"]);
    assert_eq!(done.unwrap(), views(&["b", "c", "a"]));
    let done = finish(&stated(steps(true, true)), &["a", "b", "c", "d"]);
    assert_eq!(done.unwrap(), views(&["b", "c", "a", "d"]));
    // Without the leg `a` removes first and restores at once: no gap opens.
    assert!(finish(&stated(steps(false, false)), &["a", "b", "c"]).is_err());
}

#[test]
fn a_gap_answered_by_a_restoring_remover_moves_to_one_that_opens_it() {
    // `a` ends `app.input` and makes it again, `b` only ends it, `c` needs it
    // released and `d` makes it later. By ids the builder waits `c` for `a`;
    // a leg puts `c` before `a`, so the gap moves to `b`, whose order against
    // `a` then gives way.
    let input = module("app.input");
    let provider = version(&module("app.provider"), Incarnation::Final);
    let steps = |leg: bool| {
        let made = || Resource::Object(input.clone(), Incarnation::Final);
        let mut a = ends(&[&input]);
        a.creates.push(made());
        let mut c = stating([names(&input)]);
        c.requires.push(Requirement::ReleaseGap(input.clone()));
        if leg {
            a.lifetimes.push(Lifetime::Needs(provider.clone()));
            c.lifetimes.push(Lifetime::Starts(provider.clone()));
        }
        let d = Effects {
            creates: vec![made()],
            ..Default::default()
        };
        vec![("a", a), ("b", ends(&[&input])), ("c", c), ("d", d)]
    };
    let given = ["a", "b", "c", "d"];
    assert_eq!(
        finish(&stated(steps(true)), &given).unwrap(),
        views(&["b", "c", "a", "d"])
    );
    // Without the leg nothing opens the search, and the ids stand.
    assert_eq!(
        finish(&stated(steps(false)), &given).unwrap(),
        views(&given)
    );
}

#[test]
fn a_gap_remover_states_the_incarnation_the_builders_remover_states() {
    // `a` ends the opening `app.input` and makes it again; `b` ends the
    // plan's own instance and `c` the opening one; `x` needs a gap and `d`
    // makes the object later. A leg puts `x` before `a`, and a fence keeps
    // `b` after `x`. The gap moves to `c`, which states what `a` states.
    let input = module("app.input");
    let provider = version(&module("app.provider"), Incarnation::Final);
    let removes = |incarnation| Effects {
        removes: vec![Resource::Object(input.clone(), incarnation)],
        ..Default::default()
    };
    let dialect = |base_opener: bool| {
        let mut a = removes(Incarnation::Base);
        a.creates
            .push(Resource::Object(input.clone(), Incarnation::Final));
        a.lifetimes.push(Lifetime::Needs(provider.clone()));
        let mut x = stating([names(&input), Lifetime::Starts(provider.clone())]);
        x.requires.push(Requirement::ReleaseGap(input.clone()));
        let d = Effects {
            creates: vec![Resource::Object(input.clone(), Incarnation::Final)],
            ..Default::default()
        };
        let c = if base_opener {
            removes(Incarnation::Base)
        } else {
            Effects::default()
        };
        stated(vec![
            ("a", a),
            ("b", removes(Incarnation::Final)),
            ("c", c),
            ("x", x),
            ("d", d),
        ])
    };
    let given = ["a", "b", "c", "x", "d"];
    let fence = [resolver(3, 1)];
    assert!(behind(&dialect(true), &given, &fence).is_ok());
    // With only the fenced remover of the plan's own instance left, the gap
    // has no remover that states the opening one: refused.
    assert!(behind(&dialect(false), &given, &fence).is_err());
}

#[test]
fn the_writer_orders_of_one_pair_of_steps_give_way_together() {
    // Both steps rewrite nine named objects, and a leg puts the second first.
    // Each object orders the same two steps, so giving up any proper subset
    // leaves the circle, and its subsets would spend the budget.
    let provider = version(&module("app.provider"), Incarnation::Final);
    let objects: Vec<ObjectKey> = "abcdefghj"
        .chars()
        .map(|last| module(&format!("app.object_{last}")))
        .collect();
    let writer = |fact: Lifetime, named: bool| {
        let mut fx = stating([fact]);
        for object in &objects {
            fx.rewrites
                .push(Resource::Object(object.clone(), Incarnation::Final));
            if named {
                fx.lifetimes.push(names(object));
            }
        }
        fx
    };
    let steps = |named: bool| {
        stated(vec![
            ("a", writer(Lifetime::Needs(provider.clone()), named)),
            ("b", writer(Lifetime::Starts(provider.clone()), false)),
        ])
    };
    assert_eq!(
        finish(&steps(true), &["a", "b"]).unwrap(),
        views(&["b", "a"])
    );
    // No fact names the objects, so their ids stand.
    refused_circle(finish(&steps(false), &["a", "b"]));
}

#[test]
fn an_item_off_the_refused_circle_can_give_way() {
    // Two independent parts. Three writers of `app.provider` follow a leg
    // against their ids. Apart from them `replace` ends `app.input` and makes
    // it again, `reader` needs it released, and `drop` only ends it. Giving
    // up the writers' order settles, but `reader` then runs with the object
    // standing and the check refuses. With the writers' order kept as well,
    // gap moves to `drop` and `drop, reader, replace` passes (#3313, #3292
    // round 17). The gap's remover is on no refused circle: `replace` gives
    // the gap no edge, so a search led by the circle never tries it.
    let input = module("app.input");
    let dialect = |gap: bool| {
        let mut steps = three_writers(&module("app.provider"));
        let mut replace = ends(&[&input]);
        replace
            .creates
            .push(Resource::Object(input.clone(), Incarnation::Final));
        replace.lifetimes.push(names(&input));
        let mut reader = stating([]);
        if gap {
            reader.requires.push(Requirement::ReleaseGap(input.clone()));
        }
        steps.extend([
            ("replace", replace),
            ("reader", reader),
            ("drop", ends(&[&input])),
        ]);
        stated(steps)
    };
    let given = ["end", "plain", "start", "replace", "reader", "drop"];
    let done = finish(&dialect(true), &given).unwrap();
    let names = |plan: &ChangeSet| -> Vec<String> {
        plan.changes
            .iter()
            .map(|c| format!("{:?}", c.change))
            .collect()
    };
    let at = |name: &str| {
        names(&done)
            .iter()
            .position(|n| n.contains(&format!("name: \"{name}\"")))
            .unwrap()
    };
    assert!(at("drop") < at("reader") && at("reader") < at("replace"));
    // Without the gap the writers alone give way, and the rest keep their ids.
    let plain = finish(&dialect(false), &given).unwrap();
    let at = |name: &str| {
        names(&plain)
            .iter()
            .position(|n| n.contains(&format!("name: \"{name}\"")))
            .unwrap()
    };
    assert!(at("replace") < at("reader") && at("reader") < at("drop"));
}

#[test]
fn a_symbolic_writer_chain_is_never_relaxed() {
    let mut steps = three_writers(&module("app.provider"));
    // A requirement that is met adds no order, only the symbolic effect.
    steps[1].1.symbolic.push(Clause::Require(Fact::Known(())));
    let given = ["end", "plain", "start"];
    let message = refused_circle(finish(&stated(steps.clone()), &given));
    assert!(message.contains("wait on one another"), "{message}");
    steps[1].1.symbolic.clear();
    assert!(finish(&stated(steps), &given).is_ok());
}

/// `c` needs `app.input` gone and `a` needs what `c` starts; `a` and `b` end
/// it. `b` needs `app.reader` gone; `a` and `x` end that. Only `x, b, c, a`
/// runs. `reader_named` says whether any fact names `app.reader`.
fn shared_removers(reader_named: bool) -> Vec<(&'static str, Effects)> {
    let input = module("app.input");
    let reader = module("app.reader");
    let gate = module("app.gate");
    let started = version(&input, Incarnation::Final);
    let mut c = stating([Lifetime::Starts(started.clone())]);
    c.requires.push(Requirement::Absent(input.clone()));
    c.creates
        .push(Resource::Object(gate.clone(), Incarnation::Final));
    let mut b = ends(&[&input]);
    b.requires.push(Requirement::Absent(reader.clone()));
    if reader_named {
        b.lifetimes.push(names(&reader));
    }
    let mut a = ends(&[&input, &reader]);
    a.requires.push(Requirement::Exists(gate));
    a.lifetimes.push(Lifetime::Needs(started));
    vec![("c", c), ("b", b), ("a", a), ("x", ends(&[&reader]))]
}

#[test]
fn two_needs_that_share_removers_find_one_order() {
    let valid = views(&["x", "b", "c", "a"]);
    for given in [["c", "b", "a", "x"], ["a", "b", "c", "x"]] {
        let done = finish(&stated(shared_removers(true)), &given);
        assert_eq!(done.unwrap(), valid, "{given:?}");
        // Without a fact naming it, `app.reader` keeps its lowest remover.
        refused_circle(finish(&stated(shared_removers(false)), &given));
    }
}

#[test]
fn a_declared_circle_is_never_relaxed() {
    let object = module("app.provider");
    let made = version(&object, Incarnation::Final);
    let dialect = |declared: ModuleDeps| Stated {
        steps: vec![
            ("a", writes(&object, [Lifetime::Needs(made.clone())])),
            ("b", writes(&object, [Lifetime::Starts(made.clone())])),
        ],
        declared,
        ..Default::default()
    };
    let b_follows_a = ModuleDeps::from([(
        "app.b".parse().unwrap(),
        ["app.a".parse().unwrap()].into_iter().collect(),
    )]);
    let message = refused_circle(finish(&dialect(b_follows_a), &["a", "b"]));
    assert!(message.contains("declares a dependency"), "{message}");
    assert_eq!(
        finish(&dialect(Default::default()), &["a", "b"]).unwrap(),
        views(&["b", "a"])
    );
}

#[test]
fn every_remover_behind_a_fence_is_refused() {
    // Whether a grant stands is unknown to the baseline, so only the edge from
    // a remover keeps the requirement.
    let grant = ObjectKey::Grant {
        grantee: Grantee::Public,
        target: GrantTarget::Schema("app".into()),
    };
    let started = version(&module("app.provider"), Incarnation::Final);
    let mut c = stating([Lifetime::Starts(started.clone()), names(&grant)]);
    c.requires.push(Requirement::Absent(grant.clone()));
    let dialect = stated(vec![
        ("c", c),
        ("e", stating([Lifetime::Needs(started)])),
        ("a", ends(&[&grant])),
        ("b", ends(&[&grant])),
    ]);
    let given = ["c", "e", "a", "b"];
    let error = behind(&dialect, &given, &[resolver(1, 2), resolver(1, 3)])
        .err()
        .expect("neither remover may run first");
    assert!(matches!(error, FinishError::FenceBlocked { .. }), "{error}");
    // With one remover free, it answers.
    let done = behind(&dialect, &given, &[resolver(1, 2)]).unwrap();
    assert_eq!(done.changes(), &views(&["b", "c", "e", "a"]));
}

#[test]
fn a_relaxation_never_crosses_a_region() {
    let object = module("app.provider");
    let made = version(&object, Incarnation::Final);
    let dialect = stated(vec![
        ("a", writes(&object, [Lifetime::Needs(made.clone())])),
        ("b", writes(&object, [Lifetime::Starts(made)])),
    ]);
    let region = Fence::Region {
        name: "a checked region",
        positions: vec![0, 1],
    };
    let error = behind(&dialect, &["a", "b"], &[region])
        .err()
        .expect("the region keeps `a` first");
    assert!(matches!(error, FinishError::Cycle(_)), "{error}");
    let done = behind(&dialect, &["a", "b"], &[]).unwrap();
    assert_eq!(done.changes(), &views(&["b", "a"]));
}

#[test]
fn a_removers_eligibility_comes_from_its_incarnation() {
    let input = module("app.input");
    let steps = |incarnation| {
        let provider = version(&module("app.provider"), Incarnation::Final);
        let mut first = ends(&[&input]);
        first.lifetimes.push(Lifetime::Needs(provider.clone()));
        let restore = Effects {
            creates: vec![Resource::Object(input.clone(), Incarnation::Final)],
            ..Default::default()
        };
        let second = Effects {
            removes: vec![Resource::Object(input.clone(), incarnation)],
            ..Default::default()
        };
        let mut consumer = stating([names(&input), Lifetime::Starts(provider)]);
        consumer.requires.push(Requirement::Absent(input.clone()));
        stated(vec![
            ("remove_a", first),
            ("restore", restore),
            ("remove_b", second),
            ("consumer", consumer),
        ])
    };
    let given = ["remove_a", "restore", "remove_b", "consumer"];
    // It comes after the restore, and still states the opening instance.
    assert_eq!(
        finish(&steps(Incarnation::Base), &given).unwrap(),
        views(&["remove_b", "consumer", "remove_a", "restore"])
    );
    // A remover of the plan's own instance answers nothing here.
    refused_circle(finish(&steps(Incarnation::Final), &given));
}

#[test]
fn each_requirement_keeps_its_own_remover() {
    let surface = module("app.input");
    let (one, two) = (table("t_aaaaaa"), table("t_aaaaab"));
    let provider = version(&module("app.provider"), Incarnation::Final);
    let removes = |target: &Recorded| {
        let mut fx = ends(&[&surface]);
        fx.bindings.push(ForeignKeyBinding {
            surface: surface.clone(),
            incarnation: Incarnation::Base,
            target: target.clone(),
        });
        fx
    };
    let mut first = removes(&one);
    first.lifetimes.push(Lifetime::Needs(provider.clone()));
    let mut consumer = stating([names(&surface), Lifetime::Starts(provider)]);
    consumer.requires = [&one, &two]
        .map(|target| Requirement::NotBoundTo {
            surface: surface.clone(),
            target: target.clone(),
        })
        .into();
    let dialect = stated(vec![
        ("r1", first),
        ("r2", removes(&two)),
        ("r3", removes(&one)),
        ("c", consumer),
    ]);
    let given = ["r1", "r2", "r3", "c"];
    let done = behind(&dialect, &given, &[]).unwrap();
    assert_eq!(done.changes(), &views(&["r2", "r3", "c", "r1"]));
    // One remover for each target is sealed ahead of the step that needs both.
    let into_consumer: Vec<usize> = done
        .proof()
        .edges()
        .iter()
        .filter(|edge| edge.after == 2)
        .map(|edge| edge.before)
        .collect();
    assert_eq!(into_consumer, [0, 1]);
    // `r2` is the only remover for the second target.
    let error = behind(&dialect, &given, &[resolver(3, 1)])
        .err()
        .expect("the second requirement has no remover left");
    assert!(matches!(error, FinishError::Cycle(_)), "{error}");
}

#[test]
fn a_relaxed_pair_is_not_sealed_into_the_proof() {
    let object = module("app.provider");
    let made = version(&object, Incarnation::Final);
    let dialect = stated(vec![
        ("first", writes(&object, [Lifetime::Needs(made.clone())])),
        ("second", writes(&object, [Lifetime::Starts(made)])),
        ("third", writes(&object, [])),
    ]);
    let done = behind(&dialect, &["first", "second", "third"], &[]).unwrap();
    assert_eq!(done.changes(), &views(&["second", "first", "third"]));
    let sealed: Vec<(usize, usize, OrderReason)> = done
        .proof()
        .edges()
        .iter()
        .map(|edge| (edge.before, edge.after, edge.reason))
        .collect();
    // The leg, the writer pair that stands and the pair that bridges the one
    // given up; nothing between `first` and `second` but the leg.
    assert_eq!(
        sealed,
        [
            (0, 1, OrderReason::Binding),
            (0, 2, OrderReason::Identity),
            (1, 2, OrderReason::Identity),
        ]
    );
}

/// `app.a` to `app.j` write the object, a leg asks for the last before the
/// first, and both of those write a value, which keeps them in id order.
/// Writers of one object whose last must run before its first. With `value`
/// the two ends also write a value, which never relaxes.
fn chain_of_writers(writers: &[&'static str], value: bool) -> Stated {
    let object = module("app.provider");
    let made = version(&object, Incarnation::Final);
    let mut steps: Vec<_> = writers
        .iter()
        .map(|&name| (name, writes(&object, [])))
        .collect();
    let last = steps.len() - 1;
    steps[0].1.lifetimes.push(Lifetime::Needs(made.clone()));
    steps[last].1.lifetimes.push(Lifetime::Starts(made));
    if value {
        for at in [0, last] {
            steps[at].1.rewrites.push(Resource::Column(object.clone()));
        }
    }
    stated(steps)
}

#[test]
fn the_search_budget_names_itself() {
    // Moving `j` before `a` gives up at least nine writer pairs, deeper than
    // 256 settlements reach.
    let many = ["a", "b", "c", "d", "e", "f", "g", "h", "i", "j"];
    let error =
        finish(&chain_of_writers(&many, false), &many).expect_err("no order within the budget");
    assert!(matches!(error, FinishError::Search(..)), "{error}");
    let message = error.to_string();
    for text in ["wait on one another", "stopped after 256 candidates"] {
        assert!(message.contains(text), "{message}");
    }
    // A long chain stops at the same budget: every settled candidate adds a
    // chain's worth of children, and the queue keeps only what can be tried
    // (#3293).
    let long: Vec<&'static str> = (0..1000)
        .map(|at| &*Box::leak(format!("w{at:04}").into_boxed_str()))
        .collect();
    let error =
        finish(&chain_of_writers(&long, false), &long).expect_err("no order within the budget");
    assert!(matches!(error, FinishError::Search(_, 256)), "{error}");
    // A space the search can finish ends in the first refusal alone: the value
    // write between the ends stands against the leg whatever else gives way.
    let few = ["a", "b", "c"];
    let message = refused_circle(finish(&chain_of_writers(&few, true), &few));
    assert!(!message.contains("candidates"), "{message}");
}

#[test]
fn a_named_writer_order_gives_way_to_a_declared_dependency_once_the_plan_has_a_leg() {
    // `a, b` write a named object and a declaration puts `b` first. The leg
    // `p, q` runs forward and touches neither writer.
    let object = module("app.provider");
    let made = version(&object, Incarnation::Final);
    let result = |facts: bool| {
        let mut steps = vec![
            ("a", writes(&object, [])),
            ("b", writes(&object, [])),
            ("p", stating([Lifetime::Starts(made.clone())])),
            ("q", stating([Lifetime::Needs(made.clone())])),
        ];
        if !facts {
            steps.iter_mut().for_each(|step| step.1.lifetimes.clear());
        }
        let dialect = Stated {
            steps,
            declared: ModuleDeps::from([(
                "app.a".parse().unwrap(),
                ["app.b".parse().unwrap()].into_iter().collect(),
            )]),
            ..Default::default()
        };
        finish(&dialect, &["a", "b", "p", "q"])
    };
    // The by-id order of a named object's writers is only a tie-break, so the
    // declaration wins once a leg opens the search (DEC-3250.1, #3303).
    assert_eq!(result(true).unwrap(), views(&["b", "a", "p", "q"]));
    // Without lifetime facts nothing opens it, and the refusal stands.
    refused_circle(result(false));
}

#[test]
fn the_circle_reported_first_does_not_decide_the_outcome() {
    // Two independent circles: `a, b` is a leg against the ids of two writers,
    // and `c, d` write a named object against a declared dependency.
    let provider = module("app.provider");
    let other = module("app.other");
    let made = version(&provider, Incarnation::Final);
    let dialect = |declared: ModuleDeps| Stated {
        steps: vec![
            ("a", writes(&provider, [Lifetime::Needs(made.clone())])),
            ("b", writes(&provider, [Lifetime::Starts(made.clone())])),
            ("c", writes(&other, [])),
            ("d", writes(&other, [names(&other)])),
        ],
        declared,
        ..Default::default()
    };
    let d_before_c = ModuleDeps::from([(
        "app.c".parse().unwrap(),
        ["app.d".parse().unwrap()].into_iter().collect(),
    )]);
    // Whichever circle comes first, both give way.
    assert_eq!(
        finish(&dialect(d_before_c.clone()), &["a", "b", "c", "d"]).unwrap(),
        views(&["b", "a", "d", "c"])
    );
    assert_eq!(
        finish(&dialect(d_before_c), &["c", "d", "a", "b"]).unwrap(),
        views(&["d", "c", "b", "a"])
    );
    // A value write between `c` and `d` never gives way, so the declared
    // circle is refused in both orders.
    let mut valued = dialect(ModuleDeps::from([(
        "app.c".parse().unwrap(),
        ["app.d".parse().unwrap()].into_iter().collect(),
    )]));
    for step in valued
        .steps
        .iter_mut()
        .filter(|step| ["c", "d"].contains(&step.0))
    {
        step.1.rewrites.push(Resource::Column(other.clone()));
    }
    for given in [["a", "b", "c", "d"], ["c", "d", "a", "b"]] {
        refused_circle(finish(&valued, &given));
    }
}

#[test]
fn the_shortest_cycle_does_not_decide_which_orders_give_way() {
    // #3303: the leg `d, a`; declared `a` before `c`, `b` before `c` and `b`
    // before `a`; `a, b` write `x` and `c, d` write `y` by id. The shortest
    // cycle through the leg holds only `c, d`, yet `b, d, a, c` needs both
    // writer pairs to give way.
    let x = module("app.x");
    let y = module("app.y");
    let made = version(&y, Incarnation::Final);
    let dialect = |leg: bool| Stated {
        steps: vec![
            ("a", writes(&x, leg.then(|| Lifetime::Needs(made.clone())))),
            ("b", writes(&x, [names(&x)])),
            ("c", writes(&y, [])),
            ("d", writes(&y, [Lifetime::Starts(made.clone())])),
        ],
        declared: ModuleDeps::from([
            (
                "app.a".parse().unwrap(),
                ["app.b".parse().unwrap()].into_iter().collect(),
            ),
            (
                "app.c".parse().unwrap(),
                ["app.a".parse().unwrap(), "app.b".parse().unwrap()]
                    .into_iter()
                    .collect(),
            ),
        ]),
        ..Default::default()
    };
    assert_eq!(
        finish(&dialect(true), &["a", "b", "c", "d"]).unwrap(),
        views(&["b", "d", "a", "c"])
    );
    // Without the leg nothing opens the search: `b` before `a` stands against
    // their ids and is refused.
    refused_circle(finish(&dialect(false), &["a", "b", "c", "d"]));
}

fn relaxation<'a>(
    fixed: &'a Schedule,
    edges: BTreeSet<Edge>,
    legs: &'a BTreeSet<Edge>,
    operations: &'a Operations,
    effects: &'a [Effects],
    baseline: &'a Baseline,
    modules: &'a ModuleDeps,
) -> Relaxation<'a> {
    let inputs = Inputs {
        edges,
        legs,
        operations: operations.as_slice(),
        effects,
        baseline,
        modules,
    };
    Relaxation::new(fixed, inputs, Stage::Final)
}

#[test]
fn the_kept_edge_assertion_sees_a_swapped_value_write() {
    let object = module("app.provider");
    let resource = Resource::Object(object.clone(), Incarnation::Final);
    let value = Resource::Column(object.clone());
    let operations = Operations::of_plan(&views(&["a", "b"]).changes, ModuleEdits::InPlace);
    let fixed = Schedule::new(2);
    let (baseline, modules, legs) = (Baseline::default(), ModuleDeps::new(), BTreeSet::new());
    // Both steps make the object; with `values` both also write its value.
    let effects = |values: bool| {
        let writer = || {
            let mut fx = stating([names(&object)]);
            fx.creates.push(resource.clone());
            if values {
                fx.rewrites.push(value.clone());
            }
            fx
        };
        [writer(), writer()]
    };
    let (plain, valued) = (effects(false), effects(true));
    let edges = |effects: &[Effects]| {
        graph(
            operations.as_slice(),
            effects,
            &baseline,
            &modules,
            Checks::ALL,
        )
        .edges
    };
    let plain_made = relaxation(
        &fixed,
        edges(&plain),
        &legs,
        &operations,
        &plain,
        &baseline,
        &modules,
    );
    let valued_made = relaxation(
        &fixed,
        edges(&valued),
        &legs,
        &operations,
        &valued,
        &baseline,
        &modules,
    );
    let given_up = Candidate {
        pairs: [(resource.clone(), 0, 1)].into(),
        ..Default::default()
    };
    let keeps = |relaxation: &Relaxation<'_>, candidate: &Candidate, sequence: &[usize]| {
        relaxation.keeps(&relaxation.edges_of(candidate), sequence)
    };
    assert!(keeps(&plain_made, &given_up, &[1, 0]));
    assert!(!keeps(&valued_made, &given_up, &[1, 0]));
    assert!(keeps(&valued_made, &given_up, &[0, 1]));
    // Nothing given up, every edge is held.
    assert!(!keeps(&plain_made, &Candidate::default(), &[1, 0]));
}

#[test]
fn a_step_the_refused_order_moved_is_not_chained_by_the_candidate() {
    let chained = |refused: &Schedule| {
        let mut candidate = Schedule::new(4);
        super::super::repair::retain_other_steps(&mut candidate, 4, refused.constraints());
        candidate
            .constraints()
            .iter()
            .map(|edge| (edge.before, edge.after))
            .collect::<Vec<_>>()
    };
    let mut refused = Schedule::new(4);
    refused.edge(1, 0, Source::Effect, OrderReason::Identity);
    assert_eq!(chained(&refused), [(2, 3)]);
    // Without the refused order, the pair would be sealed as it came.
    assert_eq!(chained(&Schedule::new(4)), [(0, 1), (1, 2), (2, 3)]);
}

/// Offers `changes` to the queue as one expansion of `parent`, ranked in the
/// order given.
fn extend(queue: &mut Queue, parent: &Candidate, changes: Vec<Change>, room: usize) {
    queue.expand(parent, room, |each| {
        for (rank, change) in changes.iter().enumerate() {
            each(rank, change.clone());
        }
    });
}

#[test]
fn the_queue_keeps_only_the_candidates_the_budget_can_still_try() {
    let object = Resource::Object(module("app.provider"), Incarnation::Final);
    let writers = |before: usize, after: usize| Change::Writers {
        before,
        after,
        resources: vec![object.clone()],
    };
    // One change already made: the pin group led by 0 waits for step 2.
    let parent = Candidate {
        pins: [(0, 2)].into(),
        ..Default::default()
    };
    let with = |change: &Change| parent.with(change);
    let mut queue = Queue::default();
    let changes = || {
        vec![
            writers(0, 1),
            Change::Remover { pin: 0, other: 3 },
            writers(1, 2),
            writers(2, 3),
        ]
    };
    extend(&mut queue, &parent, changes(), 2);
    // The fewest changes first, then the order they came in.
    let kept: Vec<Candidate> = queue.waiting.values().cloned().collect();
    let expected = [
        with(&Change::Remover { pin: 0, other: 3 }),
        with(&writers(0, 1)),
    ];
    assert_eq!(kept, expected);
    // The two that land past the last kept place are never built.
    assert_eq!(queue.built, 2);
    // A dropped candidate is not remembered, so it can come back; one kept is
    // not built twice into the queue.
    extend(&mut queue, &parent, vec![writers(2, 3), writers(0, 1)], 3);
    assert_eq!(queue.waiting.len(), 3);
    // Room for everything drops nothing.
    let mut roomy = Queue::default();
    extend(&mut roomy, &parent, changes(), 10);
    assert_eq!((roomy.waiting.len(), roomy.built), (4, 4));
}

/// `a, b` write `app.left` and `b, c` write `app.right`, both named, and a leg
/// puts `c` before `a`. Giving up either writer order opens that circle, yet
/// the check needs both: `o` drops `app.first` and `app.second`, `c` makes the
/// first again for `b`, and `b` makes the second again for `a`. Each made
/// object also has a remover, so neither need is an edge. `d` and `e` make
/// what `b` and `a` also need, which keeps the scheduler from running them
/// early. `remade` says whether `c` makes the first object again.
fn two_orders_one_need(remade: bool) -> Vec<(&'static str, Effects)> {
    let left = module("app.left");
    let right = module("app.right");
    let first = module("app.first");
    let second = module("app.second");
    let held = |name: &str| module(name);
    let made = version(&module("app.provider"), Incarnation::Final);
    let object = |key: &ObjectKey| Resource::Object(key.clone(), Incarnation::Final);
    let mut a = writes(&left, [names(&left), Lifetime::Needs(made.clone())]);
    a.requires.extend([
        Requirement::Exists(second.clone()),
        Requirement::Exists(held("app.late_a")),
    ]);
    let mut b = writes(&left, []);
    b.rewrites.push(object(&right));
    b.creates.push(object(&second));
    b.requires.extend([
        Requirement::Exists(first.clone()),
        Requirement::Exists(held("app.late_b")),
    ]);
    let mut c = writes(&right, [names(&right), Lifetime::Starts(made)]);
    if remade {
        c.creates.push(object(&first));
    }
    let maker = |name: &str| Effects {
        creates: vec![object(&held(name))],
        ..Default::default()
    };
    vec![
        ("o", ends(&[&first, &second])),
        ("a", a),
        ("b", b),
        ("c", c),
        ("d", maker("app.late_b")),
        ("e", maker("app.late_a")),
    ]
}

#[test]
fn a_candidate_that_settles_and_fails_the_check_is_expanded() {
    let given = ["o", "a", "b", "c", "d", "e"];
    let done = finish(&stated(two_orders_one_need(true)), &given);
    assert_eq!(done.unwrap(), views(&["o", "c", "d", "b", "e", "a"]));
    // With nothing making the first object again, no order runs.
    finish(&stated(two_orders_one_need(false)), &given).expect_err("`b` never finds it");
}

/// `a, b, c` write `app.left` and a leg puts `c` before `a`. `c` makes
/// `app.gate`, `a` removes it, and `b` needs it to exist, so only `c, b, a`
/// runs. The builder cannot tell which instance `b` reads and gives it no
/// edge (#3316, review round 19 of #3292). `gate_named` says whether a fact
/// names `app.gate`.
fn a_reader_between_its_creator_and_remover(gate_named: bool) -> Vec<(&'static str, Effects)> {
    let left = module("app.left");
    let gate = module("app.gate");
    let made = version(&module("app.provider"), Incarnation::Final);
    let mut a = writes(&left, [names(&left), Lifetime::Needs(made.clone())]);
    a.removes
        .push(Resource::Object(gate.clone(), Incarnation::Final));
    let mut b = writes(&left, []);
    b.requires.push(Requirement::Exists(gate.clone()));
    let mut c = writes(&left, [Lifetime::Starts(made)]);
    c.creates
        .push(Resource::Object(gate.clone(), Incarnation::Final));
    if gate_named {
        c.lifetimes.push(names(&gate));
    }
    vec![("a", a), ("b", b), ("c", c)]
}

#[test]
fn a_reader_the_builder_leaves_unordered_falls_between_a_chosen_creator_and_remover() {
    let given = ["a", "b", "c"];
    let done = finish(
        &stated(a_reader_between_its_creator_and_remover(true)),
        &given,
    );
    assert_eq!(done.unwrap(), views(&["c", "b", "a"]));
    // With no fact naming the gate, its writers keep their ids: `a` removes
    // it before `c` makes it, against the leg.
    finish(
        &stated(a_reader_between_its_creator_and_remover(false)),
        &given,
    )
    .expect_err("the gate's writers keep their ids");
}

#[test]
fn a_reader_follows_the_creator_that_remakes_what_a_leg_removed_first() {
    // `a, b` write `app.left` and a leg puts `b` first. `b` removes the
    // opening `app.gate`, `c` makes it again, and `a` needs it: only `b, c, a`
    // runs (review round 18 of #3292).
    let left = module("app.left");
    let gate = module("app.gate");
    let made = version(&module("app.provider"), Incarnation::Final);
    let steps = |leg: bool| {
        let mut a = writes(&left, [names(&left), names(&gate)]);
        a.requires.push(Requirement::Exists(gate.clone()));
        let mut b = writes(&left, []);
        b.removes
            .push(Resource::Object(gate.clone(), Incarnation::Base));
        if leg {
            a.lifetimes.push(Lifetime::Needs(made.clone()));
            b.lifetimes.push(Lifetime::Starts(made.clone()));
        }
        let c = Effects {
            creates: vec![Resource::Object(gate.clone(), Incarnation::Final)],
            ..Default::default()
        };
        vec![("a", a), ("b", b), ("c", c)]
    };
    let given = ["a", "b", "c"];
    assert_eq!(
        finish(&stated(steps(true)), &given).unwrap(),
        views(&["b", "c", "a"])
    );
    // Without the leg no order is refused as a cycle, so nothing opens the
    // search, and the ids leave `a` before the gate exists.
    finish(&stated(steps(false)), &given).expect_err("`a` reads no gate");
}

#[test]
fn a_release_gap_ends_at_a_creator_after_its_remover() {
    // `b` ends `app.input` and makes it again, and a leg puts `b` before `a`,
    // which ends that instance. `c` needs the gap `a` opens, and `d` makes the
    // object last. The builder puts the gap before every creator, `b` too, so
    // only the end the search chooses lets `b, a, c, d` run (review round 12
    // of #3292).
    let input = module("app.input");
    let made = version(&module("app.provider"), Incarnation::Final);
    let object = || Resource::Object(input.clone(), Incarnation::Final);
    let steps = |later: bool| {
        let mut a = Effects {
            removes: vec![object()],
            ..Default::default()
        };
        a.lifetimes.push(Lifetime::Needs(made.clone()));
        let mut b = ends(&[&input]);
        b.creates.push(object());
        b.lifetimes.push(Lifetime::Starts(made.clone()));
        let mut c = stating([names(&input)]);
        c.requires.push(Requirement::ReleaseGap(input.clone()));
        let mut steps = vec![("a", a), ("b", b), ("c", c)];
        if later {
            let d = Effects {
                creates: vec![object()],
                ..Default::default()
            };
            steps.push(("d", d));
        }
        steps
    };
    let done = finish(&stated(steps(true)), &["a", "b", "c", "d"]);
    assert_eq!(done.unwrap(), views(&["b", "a", "c", "d"]));
    // With `b` the only creator, the gap has nothing to end at.
    finish(&stated(steps(false)), &["a", "b", "c"]).expect_err("no step remakes the object");
}

#[test]
fn an_unordered_reader_may_read_the_instance_that_stood_before() {
    // `a` drops the opening `app.input`, `c` makes it again and `r` needs it.
    // All three write `app.left` in that order, and a leg puts `r` before
    // `c`: `r` must read the opening instance, so only `r, a, c` runs. No
    // creator answers `r`, so its choice is the remover it precedes (review
    // round 1 of #3330).
    let left = module("app.left");
    let input = module("app.input");
    let made = version(&module("app.provider"), Incarnation::Final);
    let steps = |leg: bool| {
        let mut a = writes(&left, [names(&left), names(&input)]);
        a.removes
            .push(Resource::Object(input.clone(), Incarnation::Base));
        let mut c = writes(&left, []);
        c.creates
            .push(Resource::Object(input.clone(), Incarnation::Final));
        let mut r = writes(&left, []);
        r.requires.push(Requirement::Exists(input.clone()));
        if leg {
            c.lifetimes.push(Lifetime::Needs(made.clone()));
            r.lifetimes.push(Lifetime::Starts(made.clone()));
        }
        vec![("a", a), ("c", c), ("r", r)]
    };
    let given = ["a", "c", "r"];
    assert_eq!(
        finish(&stated(steps(true)), &given).unwrap(),
        views(&["r", "a", "c"])
    );
    // Without the leg the ids stand: `r` reads the new instance.
    assert_eq!(
        finish(&stated(steps(false)), &given).unwrap(),
        views(&given)
    );
}

#[test]
fn an_absence_and_a_gap_on_one_object_change_their_remover_together() {
    // `x` needs `app.input` absent and released; `a` and `b` remove it and
    // `d` makes it again. Both requirements have the same removers, so they
    // are one remover group, whatever creators end the gap (review round 1
    // of #3330). A second creator `e` gives the gap an end to choose, and
    // that choice is the gap's alone.
    let input = module("app.input");
    let object = || Resource::Object(input.clone(), Incarnation::Base);
    let made = || Resource::Object(input.clone(), Incarnation::Final);
    let operations = Operations::of_plan(
        &views(&["a", "b", "x", "d", "e"]).changes,
        ModuleEdits::InPlace,
    );
    let fixed = Schedule::new(5);
    let (baseline, modules, legs) = (Baseline::default(), ModuleDeps::new(), BTreeSet::new());
    let creator = || Effects {
        creates: vec![made()],
        ..Default::default()
    };
    let mut x = stating([names(&input)]);
    x.requires.push(Requirement::Absent(input.clone()));
    x.requires.push(Requirement::ReleaseGap(input.clone()));
    let remover = || Effects {
        removes: vec![object()],
        ..Default::default()
    };
    let effects = [remover(), remover(), x, creator(), creator()];
    let relaxation = relaxation(
        &fixed,
        BTreeSet::new(),
        &legs,
        &operations,
        &effects,
        &baseline,
        &modules,
    );
    let pins = &relaxation.items.pins;
    assert_eq!(pins.len(), 2, "{pins:?}");
    assert_eq!(relaxation.leader, [0, 0]);
    assert!(pins[0].successors.is_empty());
    assert_eq!(pins[1].successors, [3, 4]);
    // The gap's end is offered once, keyed by its own pin.
    let ends: Vec<_> = relaxation
        .children(&Candidate::default(), &BTreeSet::new(), true)
        .into_iter()
        .filter_map(|change| match change {
            Change::End { pin, end } => Some((pin, end)),
            Change::Writers { .. } | Change::Remover { .. } | Change::Reader { .. } => None,
        })
        .collect();
    assert_eq!(ends, [(1, 3), (1, 4)]);
}

/// The reader choices `children` offers a candidate, as (creator, remover).
fn reader_choices(
    effects: &[Effects],
    edges: BTreeSet<Edge>,
    candidate: &Candidate,
) -> Vec<(Option<usize>, Option<usize>)> {
    settled_reader_choices(effects, edges, candidate, true)
}

/// As `reader_choices`, for a candidate that `settled` or did not.
fn settled_reader_choices(
    effects: &[Effects],
    edges: BTreeSet<Edge>,
    candidate: &Candidate,
    settled: bool,
) -> Vec<(Option<usize>, Option<usize>)> {
    let names: Vec<String> = (0..effects.len()).map(|at| format!("s{at}")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let operations = Operations::of_plan(&views(&names).changes, ModuleEdits::InPlace);
    let fixed = Schedule::new(effects.len());
    let (baseline, modules, legs) = (Baseline::default(), ModuleDeps::new(), BTreeSet::new());
    let relaxation = relaxation(
        &fixed,
        edges,
        &legs,
        &operations,
        effects,
        &baseline,
        &modules,
    );
    let edges = relaxation.edges_of(candidate);
    relaxation
        .children(candidate, &edges, settled)
        .into_iter()
        .filter_map(|change| match change {
            Change::Reader {
                creator, remover, ..
            } => Some((creator, remover)),
            Change::Writers { .. } | Change::Remover { .. } | Change::End { .. } => None,
        })
        .collect()
}

#[test]
fn a_step_that_remakes_in_place_is_never_on_both_sides_of_a_reader() {
    // `p` ends `app.input` and makes it again; `r` needs it. Reading before
    // `p` or after it are choices, but not both at once (review round 2 of
    // #3330).
    let input = module("app.input");
    let mut p = ends(&[&input]);
    p.creates
        .push(Resource::Object(input.clone(), Incarnation::Final));
    let mut r = stating([names(&input)]);
    r.requires.push(Requirement::Exists(input.clone()));
    let choices = reader_choices(&[p, r], BTreeSet::new(), &Candidate::default());
    assert_eq!(choices, [(Some(0), None), (None, Some(0))]);
}

#[test]
fn a_reader_that_removes_first_is_offered_no_choice_until_its_removers_reorder() {
    // `r` needs `app.input`, ends it and has the lowest id; `q` also ends it
    // and `c` makes it. While the removers keep their ids the builder orders
    // `r` first and reads no choice, so none is offered (review round 2 of
    // #3330). Once `r` and `q` may run in either order, the choices count.
    let input = module("app.input");
    let mut r = ends(&[&input]);
    r.requires.push(Requirement::Exists(input.clone()));
    r.lifetimes.push(names(&input));
    let c = Effects {
        creates: vec![Resource::Object(input.clone(), Incarnation::Final)],
        ..Default::default()
    };
    let effects = [r, ends(&[&input]), c];
    let removed = Resource::Object(input.clone(), Incarnation::Base);
    let writers = || {
        BTreeSet::from([Edge {
            before: 0,
            after: 1,
            source: Source::Effect,
            because: Because::WriteWrite(removed.clone()),
        }])
    };
    let root = Candidate::default();
    assert_eq!(reader_choices(&effects, writers(), &root), []);
    let reordered = Candidate {
        pairs: [(removed.clone(), 0, 1)].into(),
        ..Default::default()
    };
    assert_eq!(
        reader_choices(&effects, writers(), &reordered),
        [(None, Some(1)), (Some(2), None), (Some(2), Some(1))]
    );
}

#[test]
fn an_expansion_keeps_what_a_sorted_list_would_and_holds_no_more_than_its_room() {
    // Many removers for one pin group, offered in three orders: the
    // expansion keeps the same candidates as the sorted list, never holds
    // more than its room, and builds only what it keeps (#3327).
    let parent = Candidate::default();
    let run = |order: Vec<usize>| {
        let mut queue = Queue::default();
        queue.expand(&parent, 3, |each| {
            for &other in &order {
                each(other, Change::Remover { pin: 0, other });
            }
        });
        let kept: Vec<Candidate> = queue.waiting.into_values().collect();
        (kept, queue.held, queue.built)
    };
    let expected: Vec<Candidate> = (0..3)
        .map(|other| parent.with(&Change::Remover { pin: 0, other }))
        .collect();
    let sorted = run((0..1_000).collect());
    let shuffled = run((0..1_000).map(|i| (i * 617) % 1_000).collect());
    let descending = run((0..1_000).rev().collect());
    for (kept, held, built) in [sorted, shuffled, descending] {
        assert_eq!(kept, expected);
        assert_eq!((held, built), (3, 3));
    }
}

#[test]
fn a_child_already_seen_leaves_its_place_to_the_next_change() {
    // The best change makes a candidate already queued, so the expansion
    // takes the next one in its place: it keeps what the sorted list kept,
    // and builds the seen child and the two it keeps (#3327).
    let parent = Candidate::default();
    let mut queue = Queue::default();
    let seen = parent.with(&Change::Remover { pin: 0, other: 0 });
    queue.seen.insert(seen.clone());
    queue.expand(&parent, 2, |each| {
        for other in (0..10).rev() {
            each(other, Change::Remover { pin: 0, other });
        }
    });
    let kept: Vec<Candidate> = queue.waiting.into_values().collect();
    let expected: Vec<Candidate> = (1..3)
        .map(|other| parent.with(&Change::Remover { pin: 0, other }))
        .collect();
    assert_eq!(kept, expected);
    assert_eq!(queue.built, 3);
}

#[test]
fn an_expansion_ranks_its_children_against_the_candidates_already_waiting() {
    // 99 candidates with one change wait, and the room is 100: one child with
    // one change can still find a place, so only one change is held and one
    // child built (review round 2 of #3334).
    let parent = Candidate::default();
    let mut queue = Queue::default();
    for other in 100..199 {
        let waiting = parent.with(&Change::Remover { pin: 1, other });
        queue.seen.insert(waiting.clone());
        queue.found += 1;
        queue.waiting.insert((1, queue.found), waiting);
    }
    queue.expand(&parent, 100, |each| {
        for other in 0..100 {
            each(other, Change::Remover { pin: 0, other });
        }
    });
    assert_eq!(queue.waiting.len(), 100);
    assert_eq!((queue.held, queue.built), (1, 1));
    let last = queue.waiting.values().last().cloned();
    assert_eq!(
        last,
        Some(parent.with(&Change::Remover { pin: 0, other: 0 }))
    );
}

#[test]
fn an_expansion_stops_once_no_child_after_it_can_find_a_place() {
    // 99 candidates with one change wait and the room is 100. The two best
    // children and every other one after them are already seen. The second
    // pass meets one seen child and keeps the next, which fills the room:
    // no child ranked after it can enter, so no third pass describes them
    // (review rounds 3 and 4 of #3334).
    let parent = Candidate::default();
    let mut queue = Queue::default();
    for other in 1_000..1_099 {
        let waiting = parent.with(&Change::Remover { pin: 1, other });
        queue.seen.insert(waiting.clone());
        queue.found += 1;
        queue.waiting.insert((1, queue.found), waiting);
    }
    for other in [0, 1].into_iter().chain((4..1_000).step_by(2)) {
        queue
            .seen
            .insert(parent.with(&Change::Remover { pin: 0, other }));
    }
    let mut passes = 0;
    queue.expand(&parent, 100, |each| {
        passes += 1;
        for other in 0..1_000 {
            each(other, Change::Remover { pin: 0, other });
        }
    });
    let last = queue.waiting.values().last().cloned();
    assert_eq!(
        last,
        Some(parent.with(&Change::Remover { pin: 0, other: 2 }))
    );
    assert_eq!(queue.waiting.len(), 100);
    assert_eq!((passes, queue.built), (2, 3));
}

#[test]
fn an_expansion_builds_only_what_it_keeps_and_the_seen_children_before_it() {
    // One place is left and the 22 best children are already seen. The
    // passes take 1, 2, 5, 14 and 41 changes; the last builds the first
    // unseen child and stops, so 22 seen and one kept are built (review
    // round 4 of #3334).
    let parent = Candidate::default();
    let mut queue = Queue::default();
    for other in 0..22 {
        queue
            .seen
            .insert(parent.with(&Change::Remover { pin: 0, other }));
    }
    queue.expand(&parent, 1, |each| {
        for other in 0..1_000 {
            each(other, Change::Remover { pin: 0, other });
        }
    });
    let kept: Vec<Candidate> = queue.waiting.into_values().collect();
    assert_eq!(kept, [parent.with(&Change::Remover { pin: 0, other: 22 })]);
    assert_eq!(queue.built, 23);
}

#[test]
fn a_queue_full_of_candidates_ranked_ahead_describes_nothing() {
    // The room of 3 is taken by candidates with no changes, which every
    // child of a parent with none ranks behind: no child can enter, so the
    // expansion describes nothing and the queue stays as it was
    // (adversarial review of #3334). With one place free it describes.
    let parent = Candidate::default();
    let fill = |queue: &mut Queue, count: usize| {
        for other in 0..count {
            let waiting = parent.with(&Change::Remover { pin: 1, other });
            queue.found += 1;
            queue.waiting.insert((0, queue.found), waiting);
        }
    };
    let run = |queue: &mut Queue| {
        let mut passes = 0;
        queue.expand(&parent, 3, |each| {
            passes += 1;
            each(0, Change::Remover { pin: 0, other: 0 });
        });
        passes
    };
    let mut full = Queue::default();
    fill(&mut full, 3);
    let before: Vec<Candidate> = full.waiting.values().cloned().collect();
    assert_eq!(run(&mut full), 0);
    let after: Vec<Candidate> = full.waiting.values().cloned().collect();
    assert_eq!(after, before);
    let mut open = Queue::default();
    fill(&mut open, 2);
    assert_eq!(run(&mut open), 1);
    assert_eq!(open.waiting.len(), 3);
}

#[test]
fn a_run_of_seen_siblings_costs_few_passes() {
    // The five best children are already seen and one place is left: the
    // spare room doubles with each pass, so three passes find the sixth,
    // where one pass a sibling would take six (review round 2 of #3334).
    let parent = Candidate::default();
    let mut queue = Queue::default();
    for other in 0..5 {
        queue
            .seen
            .insert(parent.with(&Change::Remover { pin: 0, other }));
    }
    let mut passes = 0;
    queue.expand(&parent, 1, |each| {
        passes += 1;
        for other in (0..1_000).rev() {
            each(other, Change::Remover { pin: 0, other });
        }
    });
    let kept: Vec<Candidate> = queue.waiting.into_values().collect();
    assert_eq!(kept, [parent.with(&Change::Remover { pin: 0, other: 5 })]);
    assert_eq!(passes, 3);
}

#[test]
fn a_candidate_that_did_not_settle_is_offered_no_reader_choice() {
    // A reader choice only adds edges, so it cannot open the cycle of a
    // refused candidate; only a settled one is offered them (#3331).
    let input = module("app.input");
    let mut p = ends(&[&input]);
    p.creates
        .push(Resource::Object(input.clone(), Incarnation::Final));
    let mut r = stating([names(&input)]);
    r.requires.push(Requirement::Exists(input.clone()));
    let effects = [p, r];
    let root = Candidate::default();
    assert_eq!(
        settled_reader_choices(&effects, BTreeSet::new(), &root, false),
        []
    );
    assert_eq!(
        settled_reader_choices(&effects, BTreeSet::new(), &root, true),
        [(Some(0), None), (None, Some(0))]
    );
}

#[test]
fn the_step_that_opens_a_gap_is_never_offered_as_its_end() {
    // `a` ends `app.input` and makes it again and has the lowest id, `b`
    // only ends it, `d` makes it and `x` needs the gap. The builder opens
    // the gap at `a` until the pin moves, so `a` cannot also end it; once the
    // gap opens at `b`, `a` may end it (#3331).
    let input = module("app.input");
    let made = || Resource::Object(input.clone(), Incarnation::Final);
    let mut a = ends(&[&input]);
    a.creates.push(made());
    let mut x = stating([names(&input)]);
    x.requires.push(Requirement::ReleaseGap(input.clone()));
    let d = Effects {
        creates: vec![made()],
        ..Default::default()
    };
    let effects = [a, ends(&[&input]), x, d];
    let operations =
        Operations::of_plan(&views(&["a", "b", "x", "d"]).changes, ModuleEdits::InPlace);
    let fixed = Schedule::new(4);
    let (baseline, modules, legs) = (Baseline::default(), ModuleDeps::new(), BTreeSet::new());
    let relaxation = relaxation(
        &fixed,
        BTreeSet::new(),
        &legs,
        &operations,
        &effects,
        &baseline,
        &modules,
    );
    assert_eq!(
        relaxation.items.pins.len(),
        1,
        "{:?}",
        relaxation.items.pins
    );
    assert_eq!(relaxation.items.pins[0].original, 0);
    let ends_of = |candidate: &Candidate| -> Vec<usize> {
        relaxation
            .children(candidate, &BTreeSet::new(), true)
            .into_iter()
            .filter_map(|change| match change {
                Change::End { end, .. } => Some(end),
                Change::Writers { .. } | Change::Remover { .. } | Change::Reader { .. } => None,
            })
            .collect()
    };
    assert_eq!(ends_of(&Candidate::default()), [3]);
    let at_b = Candidate {
        pins: [(0, 1)].into(),
        ..Default::default()
    };
    assert_eq!(ends_of(&at_b), [0, 3]);
}
