//! The replay that finds holders by slot gives the verdicts of the one that
//! scans them all (#3557), and asks far fewer questions.
use super::slot_tests::Slotted;
use super::slots::{self, SlotEffects, Unknowns, scan_oracle};
use pbps_dialect::slots::{CatalogFacts, Namespace, Occupant, SlotKey, TableSpace};
use pbps_model::operation::{ObjectKey, Operations, PlanOwners, Snapshot};
use pbps_model::plan_names::PlanNames;
use pbps_model::*;

fn key(kind: UidKind, seed: &str) -> ObjectKey {
    let ids = IdsFile::default();
    let owners = PlanOwners::new(PlanNames::of(&[], &ids).unwrap(), &ids, &ids);
    let uid = Uid::derived(kind, seed, 0);
    let name = TableName::new("app", "source");
    let change = if kind == UidKind::Column {
        Change::Column(ColumnChange::DropColumn {
            uid,
            column: name.column("k"),
        })
    } else {
        Change::Table(TableChange::DropTable {
            uid,
            name,
            detach_from: None,
        })
    };
    Operations::of_plan(&[PlannedChange::new(change)]).as_slice()[0]
        .key(&owners)
        .unwrap()
}

/// Steps of four kinds: one with no catalog action, a table drop, a table
/// moved to another schema and a column drop, so that the replay's removal of
/// what a step frees, and its move of what a step carries, run too.
fn steps(n: usize) -> Operations {
    Operations::of_plan(
        &(0..n)
            .map(|i| match i % 4 {
                0 => PlannedChange::new(Change::Module(ModuleChange::DropModule {
                    id: ModuleId::Named(TableName::new("app", format!("dummy{i}"))),
                    kind: ModuleKind::View,
                })),
                1 => PlannedChange::new(Change::Table(TableChange::DropTable {
                    uid: Uid::derived(UidKind::Table, "dropped", i as u32),
                    name: TableName::new("app", format!("t{i}")),
                    detach_from: None,
                })),
                3 => PlannedChange::new(Change::Table(TableChange::RenameTable {
                    uid: Uid::derived(UidKind::Table, "moved", i as u32),
                    from: TableName::new("app", format!("r{i}")),
                    to: TableName::new("other", format!("r{i}")),
                    defaults: Vec::new(),
                })),
                _ => PlannedChange::new(Change::Column(ColumnChange::DropColumn {
                    uid: Uid::derived(UidKind::Column, "dropped", i as u32),
                    column: TableName::new("app", format!("t{i}")).column("c"),
                })),
            })
            .collect::<Vec<_>>(),
    )
}

struct Lcg(u64);

impl Lcg {
    fn below(&mut self, n: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        ((self.0 >> 33) as usize) % n
    }
}

struct Universe {
    slots: Vec<SlotKey>,
    holders: Vec<ObjectKey>,
}

/// Names that differ only by case, two schemas with one leaf, a type and a
/// relation of one name, and two tables' columns of one name.
fn universe() -> Universe {
    let (t0, t1) = (key(UidKind::Table, "t0"), key(UidKind::Table, "t1"));
    let spaces = [
        Namespace::Relations("a".into()),
        Namespace::Relations("b".into()),
        Namespace::Types("a".into()),
        Namespace::Routines("a".into()),
        Namespace::Table(t0, TableSpace::Columns),
        Namespace::Table(t1, TableSpace::Columns),
    ];
    let slots = spaces
        .iter()
        .flat_map(|namespace| {
            ["x", "X", "y"].map(|name| SlotKey {
                namespace: namespace.clone(),
                name: name.into(),
            })
        })
        .collect();
    let holders = (0..5)
        .map(|i| {
            key(
                if i % 2 == 0 {
                    UidKind::Table
                } else {
                    UidKind::Column
                },
                &format!("holder{i}"),
            )
        })
        .collect();
    Universe { slots, holders }
}

fn pick<'a, T>(rng: &mut Lcg, from: &'a [T]) -> &'a T {
    &from[rng.below(from.len())]
}

fn some_facts(rng: &mut Lcg, u: &Universe) -> CatalogFacts {
    let mut facts = CatalogFacts::default();
    for slot in &u.slots {
        if rng.below(4) != 0 {
            facts.compared.insert(slot.clone());
        }
    }
    for _ in 0..rng.below(8) {
        let (a, b) = (pick(rng, &u.slots).clone(), pick(rng, &u.slots).clone());
        facts.alike.insert((a, b));
    }
    for _ in 0..rng.below(3) {
        facts.occupants.push(Occupant {
            slot: pick(rng, &u.slots).clone(),
            kind: "sequence".into(),
            owner: None,
            column: None,
        });
    }
    facts
}

fn effects(rng: &mut Lcg, u: &Universe, n: usize) -> Vec<SlotEffects> {
    let each = |rng: &mut Lcg, most: usize| -> Vec<(SlotKey, ObjectKey)> {
        (0..rng.below(most + 1))
            .map(|_| (pick(rng, &u.slots).clone(), pick(rng, &u.holders).clone()))
            .collect()
    };
    (0..n)
        .map(|_| SlotEffects {
            reads: each(rng, 1),
            claims: each(rng, 2),
            releases: each(rng, 2),
            inherited: Vec::new(),
            intermediate: each(rng, 1).into_iter().map(|(slot, _)| slot).collect(),
        })
        .collect()
}

#[test]
fn finding_holders_by_slot_gives_the_verdicts_of_asking_every_holder() {
    let u = universe();
    let ids = IdsFile::default();
    let schema = Schema::default();
    let owners = PlanOwners::new(PlanNames::of(&[], &ids).unwrap(), &ids, &ids);
    let before = Snapshot {
        schema: &schema,
        ids: &ids,
    };
    let (mut cells, mut refused, mut listed) = (0, 0, 0);
    let moves_before = slots::comparisons::moves();
    for seed in 0..120u64 {
        let mut rng = Lcg(seed);
        for n in [0, 1, 2, 3, 7] {
            let ops = steps(n);
            let mut slots = slots::Slots::default().with_effects(effects(&mut rng, &u, n));
            for _ in 0..rng.below(5) {
                slots.catalog_owned.insert(
                    pick(&mut rng, &u.slots).clone(),
                    pick(&mut rng, &u.holders).clone(),
                );
            }
            let facts = some_facts(&mut rng, &u);
            for exact in [true, false] {
                let dialect = Slotted { exact };
                for facts in [None, Some(&facts)] {
                    for unknowns in [Unknowns::Dropped, Unknowns::Listed] {
                        let by_slot = slots::verify(
                            ops.as_slice(),
                            &slots,
                            &dialect,
                            facts,
                            &owners,
                            before,
                            unknowns,
                        )
                        .map_err(|e| e.to_string());
                        let by_scan = scan_oracle::verify_by_scan(
                            ops.as_slice(),
                            &slots,
                            &dialect,
                            facts,
                            &owners,
                            before,
                            unknowns,
                        )
                        .map_err(|e| e.to_string());
                        assert_eq!(
                            by_slot,
                            by_scan,
                            "seed {seed}, {n} steps, exact {exact}, facts {}, {unknowns:?}",
                            facts.is_some()
                        );
                        cells += 1;
                        if let Ok((violations, skipped)) = &by_slot {
                            refused += usize::from(!violations.is_empty());
                            listed += usize::from(!skipped.is_empty());
                        }
                    }
                }
            }
        }
    }
    // The family reaches refusals and unanswered comparisons, so agreement
    // is not agreement about nothing.
    assert_eq!(cells, 120 * 5 * 2 * 2 * 2);
    // The indexed replay reached the branch that moves held names, on steps
    // that move a table to another schema.
    assert_eq!(slots::comparisons::moves() - moves_before, 120 * 2 * 2 * 2);
    assert!(refused > 400, "only {refused} cells refuse something");
    assert!(listed > 100, "only {listed} cells list a comparison");
}

#[test]
fn a_claim_on_a_name_a_catalog_row_holds_is_refused_at_the_first_holder() {
    let u = universe();
    let ids = IdsFile::default();
    let schema = Schema::default();
    let owners = PlanOwners::new(PlanNames::of(&[], &ids).unwrap(), &ids, &ids);
    let before = Snapshot {
        schema: &schema,
        ids: &ids,
    };
    let ops = steps(1);
    let name = u.slots[0].clone();
    let mut fx = SlotEffects::default();
    fx.claims.push((name.clone(), u.holders[0].clone()));
    let mut slots = slots::Slots::default().with_effects(vec![fx]);
    slots
        .catalog_owned
        .insert(name.clone(), u.holders[1].clone());
    let (violations, _) = slots::verify(
        ops.as_slice(),
        &slots,
        &Slotted { exact: true },
        None,
        &owners,
        before,
        Unknowns::Dropped,
    )
    .unwrap();
    assert!(matches!(
        violations.as_slice(),
        [slots::SlotViolation::Contested { slot, .. }] if *slot == name
    ));
    // Another spelling of the name is not the held one under an exact rule.
    let mut other = slots.clone();
    other.catalog_owned.clear();
    other
        .catalog_owned
        .insert(u.slots[1].clone(), u.holders[1].clone());
    let (violations, _) = slots::verify(
        ops.as_slice(),
        &other,
        &Slotted { exact: true },
        None,
        &owners,
        before,
        Unknowns::Dropped,
    )
    .unwrap();
    assert!(violations.is_empty(), "{violations:?}");
}

/// What a plan over `n` tables costs the replay, as the comparisons it makes
/// and the positions it writes into or takes out of its slot index: each
/// table has twelve columns held at the start, and a step adds one more. The
/// steps are table drops when `drops`, each a catalog action.
fn cost_over(n: usize, drops: bool) -> (usize, usize) {
    let ids = IdsFile::default();
    let schema = Schema::default();
    let owners = PlanOwners::new(PlanNames::of(&[], &ids).unwrap(), &ids, &ids);
    let before = Snapshot {
        schema: &schema,
        ids: &ids,
    };
    let ops = Operations::of_plan(
        &(0..n)
            .map(|i| {
                PlannedChange::new(if drops {
                    Change::Table(TableChange::DropTable {
                        uid: Uid::derived(UidKind::Table, "dropped", i as u32),
                        name: TableName::new("app", format!("t{i}")),
                        detach_from: None,
                    })
                } else {
                    Change::Module(ModuleChange::DropModule {
                        id: ModuleId::Named(TableName::new("app", format!("dummy{i}"))),
                        kind: ModuleKind::View,
                    })
                })
            })
            .collect::<Vec<_>>(),
    );
    let mut fx = vec![SlotEffects::default(); n];
    let mut slots = slots::Slots::default();
    for (i, step) in fx.iter_mut().enumerate() {
        let table = key(UidKind::Table, &format!("table{i}"));
        let space = |name: &str| SlotKey {
            namespace: Namespace::Table(table.clone(), TableSpace::Columns),
            name: name.into(),
        };
        for c in 0..12 {
            slots
                .catalog_owned
                .insert(space(&format!("c{c}")), table.clone());
        }
        step.claims
            .push((space("x"), key(UidKind::Column, &format!("x{i}"))));
    }
    let slots = slots.with_effects(fx);
    let dialect = Slotted { exact: false };
    let (from, written) = (slots::comparisons::made(), slots::comparisons::writes());
    let (violations, _) = slots::verify(
        ops.as_slice(),
        &slots,
        &dialect,
        None,
        &owners,
        before,
        Unknowns::Dropped,
    )
    .unwrap();
    assert!(violations.is_empty(), "{violations:?}");
    (
        slots::comparisons::made() - from,
        slots::comparisons::writes() - written,
    )
}

#[test]
fn the_replay_of_a_plan_over_forty_tables_compares_ten_times_what_four_tables_do() {
    let (four, forty) = (cost_over(4, false), cost_over(40, false));
    assert_eq!((four.0, forty.0), (EXPECT_FOUR, EXPECT_FORTY));
}

#[test]
fn a_plan_dropping_forty_tables_writes_the_index_ten_times_what_four_do() {
    let (four, forty) = (cost_over(4, true).1, cost_over(40, true).1);
    assert_eq!((four, forty), (WRITES_FOUR, WRITES_FORTY));
}

const EXPECT_FOUR: usize = 48;
const EXPECT_FORTY: usize = 480;
const WRITES_FOUR: usize = 52;
const WRITES_FORTY: usize = 520;
