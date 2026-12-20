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

/// A baseline of three tables, one with a column, and a plan of steps that
/// drop, move to another schema or change them, with catalog rows that
/// belong to them: the family that makes the replay free and transfer
/// holders, which the first family cannot (its rows have no owner).
struct Owned {
    ops: Operations,
    neutral: Operations,
    before: Schema,
    before_ids: IdsFile,
    after_ids: IdsFile,
    facts: CatalogFacts,
}

fn app(table: &str) -> TableName {
    TableName::new("app", table)
}

fn relation(schema: &str, name: &str) -> SlotKey {
    SlotKey {
        namespace: Namespace::Relations(schema.into()),
        name: name.into(),
    }
}

fn owned_cell(rng: &mut Lcg) -> Owned {
    let tables = ["a", "b", "c"];
    let uid = |t: &str| Uid::derived(UidKind::Table, t, 0);
    let column_uid = Uid::derived(UidKind::Column, "c.k", 0);
    let mut before = Schema::default();
    let (mut before_ids, mut after_ids) = (IdsFile::default(), IdsFile::default());
    for t in tables {
        before.tables.insert(app(t), Table::default());
        before_ids.tables.insert(uid(t), app(t));
    }
    before
        .tables
        .get_mut(&app("c"))
        .unwrap()
        .columns
        .insert("k".into(), Column::new("int".parse().unwrap()));
    before_ids
        .columns
        .insert(column_uid.clone(), app("c").column("k"));
    // What each table does: nothing, is dropped or moves to another schema.
    let mut steps: Vec<(Change, Change)> = Vec::new();
    let neutral = |i: usize| {
        Change::Module(ModuleChange::DropModule {
            id: ModuleId::Named(TableName::new("app", format!("dummy{i}"))),
            kind: ModuleKind::View,
        })
    };
    let mut column_stays = true;
    for t in tables {
        let at = |schema: &str| TableName::new(schema, t);
        match rng.below(3) {
            0 => {
                after_ids.tables.insert(uid(t), app(t));
                if t == "c" {
                    after_ids
                        .columns
                        .insert(column_uid.clone(), app("c").column("k"));
                }
            }
            1 => {
                column_stays &= t != "c";
                steps.push((
                    Change::Table(TableChange::DropTable {
                        uid: uid(t),
                        name: app(t),
                        detach_from: None,
                    }),
                    neutral(steps.len()),
                ));
            }
            _ => {
                column_stays &= t != "c";
                after_ids.tables.insert(uid(t), at("other"));
                if t == "c" {
                    after_ids
                        .columns
                        .insert(column_uid.clone(), at("other").column("k"));
                }
                steps.push((
                    Change::Table(TableChange::RenameTable {
                        uid: uid(t),
                        from: app(t),
                        to: at("other"),
                        defaults: Vec::new(),
                    }),
                    neutral(steps.len()),
                ));
            }
        }
    }
    if column_stays && rng.below(2) == 0 {
        after_ids.columns.remove(&column_uid);
        steps.push((
            Change::Column(ColumnChange::DropColumn {
                uid: column_uid,
                column: app("c").column("k"),
            }),
            neutral(steps.len()),
        ));
    }
    for i in (1..steps.len()).rev() {
        steps.swap(i, rng.below(i + 1));
    }
    let plan = |pick: fn(&(Change, Change)) -> &Change| {
        Operations::of_plan(
            &steps
                .iter()
                .map(|step| PlannedChange::new(pick(step).clone()))
                .collect::<Vec<_>>(),
        )
    };
    let mut facts = CatalogFacts::default();
    for _ in 0..1 + rng.below(4) {
        let owner = tables[rng.below(3)];
        facts.occupants.push(Occupant {
            slot: relation("app", ["s", "t"][rng.below(2)]),
            kind: "sequence".into(),
            owner: Some(app(owner)),
            column: (owner == "c" && rng.below(2) == 0).then(|| "k".into()),
        });
    }
    Owned {
        ops: plan(|step| &step.0),
        neutral: plan(|step| &step.1),
        before,
        before_ids,
        after_ids,
        facts,
    }
}

#[test]
fn finding_holders_by_slot_gives_the_verdicts_of_asking_every_holder_when_owners_move_and_drop() {
    let holders: Vec<ObjectKey> = (0..3)
        .map(|i| key(UidKind::Table, &format!("claimant{i}")))
        .collect();
    let slots: Vec<SlotKey> = ["app", "other"]
        .iter()
        .flat_map(|schema| ["s", "t"].map(|name| relation(schema, name)))
        .collect();
    let (mut cells, mut transferred, mut refused_moved, mut freed) = (0, 0, 0, 0);
    for seed in 0..400u64 {
        let mut rng = Lcg(seed);
        let cell = owned_cell(&mut rng);
        let n = cell.ops.as_slice().len();
        let rows: Vec<SlotEffects> = (0..n)
            .map(|_| {
                let mut each = |most: usize| -> Vec<(SlotKey, ObjectKey)> {
                    (0..rng.below(most + 1))
                        .map(|_| {
                            (
                                pick(&mut rng, &slots).clone(),
                                pick(&mut rng, &holders).clone(),
                            )
                        })
                        .collect()
                };
                SlotEffects {
                    reads: Vec::new(),
                    claims: each(2),
                    releases: Vec::new(),
                    inherited: Vec::new(),
                    intermediate: Vec::new(),
                }
            })
            .collect();
        let slots_of = slots::Slots::default().with_effects(rows);
        let changes: Vec<PlannedChange> = cell
            .ops
            .as_slice()
            .iter()
            .map(|op| PlannedChange::new(op.change().clone()))
            .collect();
        let names = PlanNames::of(&changes, &cell.after_ids).unwrap();
        let owners = PlanOwners::new(names, &cell.before_ids, &cell.after_ids);
        let before = Snapshot {
            schema: &cell.before,
            ids: &cell.before_ids,
        };
        for exact in [true, false] {
            let dialect = Slotted { exact };
            for unknowns in [Unknowns::Dropped, Unknowns::Listed] {
                let run = |ops: &Operations, oracle: bool| {
                    let args = (
                        ops.as_slice(),
                        &slots_of,
                        &dialect,
                        Some(&cell.facts),
                        &owners,
                        before,
                        unknowns,
                    );
                    if oracle {
                        scan_oracle::verify_by_scan(
                            args.0, args.1, args.2, args.3, args.4, args.5, args.6,
                        )
                    } else {
                        slots::verify(args.0, args.1, args.2, args.3, args.4, args.5, args.6)
                    }
                    .map_err(|e| e.to_string())
                };
                let by_slot = run(&cell.ops, false);
                let by_scan = run(&cell.ops, true);
                assert_eq!(
                    by_slot, by_scan,
                    "seed {seed}, exact {exact}, {unknowns:?}, {:?}",
                    cell.facts.occupants
                );
                cells += 1;
                let Ok((violations, _)) = &by_slot else {
                    continue;
                };
                // A moved occupant holds its name at the destination: a claim
                // there names it.
                let names_moved = |v: &slots::SlotViolation| match v {
                    slots::SlotViolation::Held { slot, holder, .. }
                    | slots::SlotViolation::Contested { slot, holder, .. } => {
                        slot.namespace == Namespace::Relations("other".into())
                            && holder.starts_with("an unmanaged")
                    }
                    slots::SlotViolation::MissingInput { .. }
                    | slots::SlotViolation::IntermediateHeld { .. }
                    | slots::SlotViolation::Edge { .. } => false,
                };
                transferred += usize::from(violations.iter().any(names_moved));
                refused_moved +=
                    usize::from(violations.iter().any(|v| {
                        names_moved(v) && !matches!(v, slots::SlotViolation::Edge { .. })
                    }));
                // The drops mattered: the same plan with its steps made
                // neutral is judged differently.
                if run(&cell.neutral, true) != by_scan {
                    freed += 1;
                }
            }
        }
    }
    assert_eq!(cells, 400 * 2 * 2);
    assert!(
        transferred > 100,
        "only {transferred} cells transfer a holder"
    );
    assert!(
        refused_moved > 100,
        "only {refused_moved} refuse a moved holder"
    );
    assert!(
        freed > 100,
        "only {freed} cells are decided by a drop or a move"
    );
}
