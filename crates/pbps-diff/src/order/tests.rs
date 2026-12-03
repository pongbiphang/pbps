//! The verifier and the graph, on the negatives the issue names and the
//! guard checks that show each one needs what it uses (#1954).

use std::collections::BTreeSet;

use indexmap::IndexMap;
use pbps_model::ColumnChange;
use pbps_model::ConstraintChange;
use pbps_model::GrantChange;
use pbps_model::IndexChange;
use pbps_model::ModuleChange;
use pbps_model::PartitionChange;
use pbps_model::RowChange;
use pbps_model::TableChange;
use pbps_model::TablePropertyChange;
use pbps_model::operation::{
    Effects, Incarnation, ModuleEdits, ObjectKey, Operation, Operations, Origin, PlanOwners,
    Requirement, Resource, Snapshot, Source as Origin_, effects,
};
use pbps_model::plan_names::PlanNames;
use pbps_model::{
    Change, Column, ColumnRef, ColumnType, ForeignKey, IdsFile, Module, ModuleDeps, ModuleId,
    ModuleKind, PlannedChange, ReferentialAction, Row, RowKey, Schema, Table, TableName, Uid,
    UidKind, Value,
};

use super::edges::{Baseline, Because, Checks, graph};
use super::verify::{Violation, verify, verify_with};

fn uid(kind: UidKind, name: &str) -> Uid {
    Uid::derived(kind, name, 0)
}
fn t(name: &str) -> TableName {
    TableName::new("app", name)
}
fn int() -> ColumnType {
    "int".parse().unwrap()
}
fn p(change: Change) -> PlannedChange {
    PlannedChange::new(change)
}
fn table_with(columns: &[&str]) -> Table {
    let mut cols = IndexMap::new();
    for c in columns {
        cols.insert((*c).into(), Column::new(int()));
    }
    Table {
        columns: cols,
        ..Table::default()
    }
}

/// A plan, its two ends and their identity files: everything a verification
/// needs.
struct Plan {
    logical: Vec<PlannedChange>,
    before: Schema,
    after: Schema,
    before_ids: IdsFile,
    after_ids: IdsFile,
}

impl Plan {
    fn ids(tables: &[&str], columns: &[(&str, &str)]) -> IdsFile {
        let mut ids = IdsFile::default();
        for name in tables {
            ids.tables.insert(uid(UidKind::Table, name), t(name));
        }
        for (table, column) in columns {
            ids.columns.insert(
                uid(UidKind::Column, &format!("{table}.{column}")),
                t(table).column(*column),
            );
        }
        ids
    }

    /// Every operation's effects, in the logical order, and the baseline.
    fn analysed(&self, modules: ModuleEdits) -> (Operations, Vec<Effects>, Baseline) {
        let ops = Operations::of_plan(&self.logical, modules);
        let names = PlanNames::of(&self.logical, &self.after_ids).unwrap();
        let owners = PlanOwners::new(names, &self.before_ids, &self.after_ids);
        let (before, after) = (
            Snapshot {
                schema: &self.before,
                ids: &self.before_ids,
            },
            Snapshot {
                schema: &self.after,
                ids: &self.after_ids,
            },
        );
        let fx: Vec<Effects> = ops
            .iter()
            .map(|op| effects(op, &owners, before, after).unwrap())
            .collect();
        let baseline = Baseline::of(before, &owners).expect("read the test baseline");
        (ops, fx, baseline)
    }
}

fn run(
    ops: &Operations,
    fx: &[Effects],
    baseline: &Baseline,
    order: &[usize],
    declared: &ModuleDeps,
    checks: Checks,
) -> Vec<Violation> {
    let reordered = crate::order::reordered_operations(ops, order);
    let effects: Vec<Effects> = order.iter().map(|&i| fx[i].clone()).collect();
    verify_with(reordered.as_slice(), &effects, baseline, declared, checks)
}

fn create_then_add_column() -> Plan {
    let (tid, cid) = (uid(UidKind::Table, "t"), uid(UidKind::Column, "t.c"));
    let after_table = table_with(&["c"]);
    let mut after = Schema::default();
    after.tables.insert(t("t"), after_table);
    Plan {
        logical: vec![
            p(Change::Table(TableChange::CreateTable {
                uid: tid,
                name: t("t"),
                table: Box::new(table_with(&[])),
                beside_default: None,
                moves_at_most: None,
            })),
            p(Change::Column(ColumnChange::AddColumn {
                uid: cid,
                table: t("t"),
                name: "c".into(),
                column: Box::new(Column::new(int())),
            })),
        ],
        before: Schema::default(),
        after,
        before_ids: IdsFile::default(),
        after_ids: Plan::ids(&["t"], &[("t", "c")]),
    }
}

fn shadow(plan: &Plan) -> (Operations, super::Shadowed) {
    let ops = Operations::of_plan(&plan.logical, ModuleEdits::InPlace);
    let names = PlanNames::of(&plan.logical, &plan.after_ids).unwrap();
    let owners = PlanOwners::new(names, &plan.before_ids, &plan.after_ids);
    let analysed = super::analyse(
        &ops,
        &owners,
        Snapshot {
            schema: &plan.before,
            ids: &plan.before_ids,
        },
        Snapshot {
            schema: &plan.after,
            ids: &plan.after_ids,
        },
        &pbps_dialect::MinimalDialect,
    )
    .expect("read the analysis baseline");
    (ops, analysed)
}

fn drop_check_on_undeclared_table(table: &str) -> PlannedChange {
    p(Change::Constraint(ConstraintChange::DropCheck {
        table: t(table),
        name: "ck".into(),
    }))
}

#[test]
fn unread_steps_refuse_complete_effect_access() {
    use pbps_model::operation::OwnerError;
    let mut plan = create_then_add_column();
    plan.logical
        .insert(1, drop_check_on_undeclared_table("first"));
    plan.logical.push(drop_check_on_undeclared_table("last"));
    let (ops, analysed) = shadow(&plan);
    let refused = analysed
        .effects()
        .expect_err("an unread step refuses complete effects");
    let steps = ops.as_slice();
    let error = |at: usize, table| OwnerError::Unmanaged {
        name: t(table).shown().to_string(),
        spelling: steps[at].origin().spelling(),
    };
    assert_eq!(refused.id, steps[1].id());
    assert_eq!(refused.error, error(1, "first"));
    // Inspect alignment without treating the unread steps as independent.
    let (effects, unread) = analysed.effects_with_unread();
    assert_eq!(effects.len(), ops.len());
    assert_eq!(effects[1], Effects::default());
    assert_eq!(effects[3], Effects::default());
    assert_ne!(effects[0], Effects::default());
    assert_ne!(effects[2], Effects::default());
    assert_eq!(unread.len(), 2);
    assert_eq!(unread[0].id, refused.id);
    assert_eq!(unread[0].error, refused.error);
    assert_eq!(unread[1].id, steps[3].id());
    assert_eq!(unread[1].error, error(3, "last"));
}

#[test]
fn readable_steps_supply_both_effect_views() {
    let (ops, analysed) = shadow(&create_then_add_column());
    let complete = analysed.effects().expect("read every step");
    assert_eq!(complete.len(), ops.len());
    assert!(complete.iter().all(|fx| *fx != Effects::default()));
    // A fully read plan has no unread steps to account for.
    let (effects, unread) = analysed.effects_with_unread();
    assert_eq!(effects, complete);
    assert!(unread.is_empty());
}

#[test]
fn rewrite_ordering_refuses_an_unread_step_without_a_trigger() {
    let plan = create_then_add_column();
    let order = |changes| {
        super::before_rewrites(
            super::propose(pbps_model::ChangeSet { changes }),
            crate::Side {
                schema: &plan.before,
                ids: &plan.before_ids,
            },
            crate::Side {
                schema: &plan.after,
                ids: &plan.after_ids,
            },
            &pbps_dialect::MinimalDialect,
            &ModuleDeps::new(),
            None,
        )
    };
    let unchanged = order(plan.logical.clone()).expect("a fully read plan has no trigger");
    assert_eq!(unchanged.changes().changes, plan.logical);

    let error = order(vec![drop_check_on_undeclared_table("unknown")])
        .expect_err("an unread step refuses rewrite ordering");
    assert_eq!(
        error,
        "no managed object is recorded under `app.unknown` (before change 0)"
    );
}

/// Parent and child tables, the child's key into the parent, both dropped.
fn two_dropped_tables() -> Plan {
    let mut child = table_with(&["pid"]);
    child.foreign_keys.insert(
        "fk".into(),
        ForeignKey {
            columns: vec!["pid".into()],
            references_table: t("parent"),
            references_columns: vec!["id".into()],
            on_delete: ReferentialAction::default(),
            on_update: ReferentialAction::default(),
        },
    );
    let mut before = Schema::default();
    before.tables.insert(t("parent"), table_with(&["id"]));
    before.tables.insert(t("child"), child);
    let drop = |name: &str| {
        p(Change::Table(TableChange::DropTable {
            uid: uid(UidKind::Table, name),
            name: t(name),
            detach_from: None,
        }))
    };
    Plan {
        // The child first: its key is gone before the table it points at.
        logical: vec![drop("child"), drop("parent")],
        before,
        after: Schema::default(),
        before_ids: Plan::ids(&["parent", "child"], &[("parent", "id"), ("child", "pid")]),
        after_ids: IdsFile::default(),
    }
}

#[test]
fn an_add_column_before_its_create_table_is_refused_by_the_requirement_it_misses() {
    let plan = create_then_add_column();
    let (ops, fx, baseline) = plan.analysed(ModuleEdits::InPlace);
    let none = ModuleDeps::new();
    assert_eq!(
        run(&ops, &fx, &baseline, &[0, 1], &none, Checks::ALL),
        [],
        "the order the differ makes is accepted"
    );
    let violations = run(&ops, &fx, &baseline, &[1, 0], &none, Checks::ALL);
    assert!(
        violations.iter().any(|v| matches!(
            v,
            Violation::Unmet { requirement: Requirement::Exists(ObjectKey::Table(_)), operation }
                if operation.source() == 1
        )),
        "{violations:?}"
    );
}

/// A key into a table the project does not declare (DEC-2993.1): its own
/// facts are stated and ordered, and nothing is said of the table it points at.
#[test]
fn a_key_into_an_undeclared_table_is_ordered_by_its_other_facts() {
    let mut plan = create_then_add_column();
    plan.logical
        .push(p(Change::Constraint(ConstraintChange::AddForeignKey {
            table: t("t"),
            name: "fk".into(),
            constraint: Box::new(ForeignKey {
                columns: vec!["c".into()],
                references_table: t("far"),
                references_columns: vec!["id".into()],
                on_delete: ReferentialAction::default(),
                on_update: ReferentialAction::default(),
            }),
        })));
    let (ops, fx, baseline) = plan.analysed(ModuleEdits::InPlace);
    let none = ModuleDeps::new();
    assert_eq!(
        run(&ops, &fx, &baseline, &[0, 1, 2], &none, Checks::ALL),
        [],
        "the order the differ makes is accepted"
    );
    let tables = fx[2]
        .requires
        .iter()
        .filter(|r| matches!(r, Requirement::Exists(ObjectKey::Table(_))))
        .count();
    assert_eq!(tables, 1, "only the key's own table is required to exist");
    let violations = run(&ops, &fx, &baseline, &[0, 2, 1], &none, Checks::ALL);
    assert!(
        violations.iter().any(|v| matches!(
            v,
            Violation::Unmet { requirement: Requirement::Exists(ObjectKey::Column(_)), operation }
                if operation.source() == 2
        )),
        "the key still waits for its own column: {violations:?}"
    );
}

#[test]
fn two_dropped_tables_with_the_referenced_one_first_are_refused_by_the_baseline_s_key() {
    let plan = two_dropped_tables();
    let (ops, fx, baseline) = plan.analysed(ModuleEdits::InPlace);
    let none = ModuleDeps::new();
    assert_eq!(
        run(&ops, &fx, &baseline, &[0, 1], &none, Checks::ALL),
        [],
        "the child first is accepted"
    );
    let violations = run(&ops, &fx, &baseline, &[1, 0], &none, Checks::ALL);
    assert!(
        violations.iter().any(|v| matches!(
            v,
            Violation::StillPresent { key: ObjectKey::Part { .. }, operation }
                if operation.source() == 1
        )),
        "{violations:?}"
    );
    // Guard: without the baseline model nothing says the key stands, neither
    // to the effects of the drop nor to the replay, and the negative passes
    // wrongly.
    let blind = Plan {
        before: Schema::default(),
        ..two_dropped_tables()
    };
    let (ops, fx, _) = blind.analysed(ModuleEdits::InPlace);
    let ignored = Checks {
        baseline: false,
        ..Checks::ALL
    };
    assert_eq!(
        run(&ops, &fx, &Baseline::empty(), &[1, 0], &none, ignored),
        []
    );
}

fn view(name: &str) -> (ModuleId, Module) {
    (
        ModuleId::Named(t(name)),
        Module {
            kind: ModuleKind::View,
            definition: "SELECT 1 AS id".into(),
            description: None,
            options: Default::default(),
        },
    )
}

#[test]
fn a_broken_depends_on_is_refused_as_declared() {
    let ((input_id, input), (dependent_id, dependent)) = (view("v1"), view("v2"));
    let logical = vec![
        p(Change::Module(ModuleChange::CreateModule {
            id: input_id.clone(),
            module: Box::new(input),
        })),
        p(Change::Module(ModuleChange::CreateModule {
            id: dependent_id.clone(),
            module: Box::new(dependent),
        })),
    ];
    let plan = Plan {
        logical,
        before: Schema::default(),
        after: Schema::default(),
        before_ids: IdsFile::default(),
        after_ids: IdsFile::default(),
    };
    let (ops, fx, baseline) = plan.analysed(ModuleEdits::InPlace);
    let declared: ModuleDeps = [(dependent_id, BTreeSet::from([input_id]))].into();
    assert_eq!(
        run(&ops, &fx, &baseline, &[0, 1], &declared, Checks::ALL),
        []
    );
    let violations = run(&ops, &fx, &baseline, &[1, 0], &declared, Checks::ALL);
    assert!(
        violations
            .iter()
            .any(|v| matches!(v, Violation::BrokenDeclared { .. })),
        "{violations:?}"
    );
    // Not declared, nothing orders two views that name nothing of each other.
    assert_eq!(
        run(
            &ops,
            &fx,
            &baseline,
            &[1, 0],
            &ModuleDeps::new(),
            Checks::ALL
        ),
        []
    );
}

/// Two rows inserted into one table: a synthetic pair of writes to the
/// table's values, whose final state depends on which runs last.
fn two_rows_of_one_table() -> Plan {
    let mut after = Schema::default();
    after.tables.insert(t("t"), table_with(&["id"]));
    let ids = Plan::ids(&["t"], &[("t", "id")]);
    Plan {
        logical: vec![row("t", "1"), row("t", "2")],
        before: after.clone(),
        after,
        before_ids: ids.clone(),
        after_ids: ids,
    }
}

#[test]
fn two_writes_to_one_resource_swapped_from_their_base_order_are_refused() {
    let plan = two_rows_of_one_table();
    let (ops, fx, baseline) = plan.analysed(ModuleEdits::InPlace);
    let none = ModuleDeps::new();
    assert_eq!(run(&ops, &fx, &baseline, &[0, 1], &none, Checks::ALL), []);
    let violations = run(&ops, &fx, &baseline, &[1, 0], &none, Checks::ALL);
    assert!(
        violations.iter().any(|v| matches!(
            v,
            Violation::Edge { edge, .. } if matches!(edge.because, Because::WriteWrite(_))
        )),
        "{violations:?}"
    );
    // Guard: without the write-write rule nothing orders the pair.
    let ignored = Checks {
        write_write: false,
        ..Checks::ALL
    };
    assert_eq!(run(&ops, &fx, &baseline, &[1, 0], &none, ignored), []);
}

fn row(table: &str, key: &str) -> PlannedChange {
    p(Change::Row(RowChange::InsertRow {
        table: t(table),
        key_column: "id".into(),
        identity_key: false,
        key: RowKey::from(key),
        row: [("id".into(), Value::Text(key.into()))]
            .into_iter()
            .collect::<Row>(),
        defaults: Default::default(),
        types: Default::default(),
    }))
}

#[test]
fn row_writes_to_different_tables_with_no_key_between_them_get_no_edge() {
    let mut after = Schema::default();
    after.tables.insert(t("a"), table_with(&["id"]));
    after.tables.insert(t("b"), table_with(&["id"]));
    let ids = Plan::ids(&["a", "b"], &[("a", "id"), ("b", "id")]);
    let plan = Plan {
        logical: vec![row("a", "x"), row("b", "y")],
        before: after.clone(),
        after,
        before_ids: ids.clone(),
        after_ids: ids,
    };
    let (ops, fx, baseline) = plan.analysed(ModuleEdits::InPlace);
    let g = graph(
        ops.as_slice(),
        &fx,
        &baseline,
        &ModuleDeps::new(),
        Checks::ALL,
    );
    assert!(g.edges.is_empty(), "{:?}", g.edges);
    let none = ModuleDeps::new();
    for order in [[0, 1], [1, 0]] {
        assert_eq!(run(&ops, &fx, &baseline, &order, &none, Checks::ALL), []);
    }
    // Negative: two rows of one table do keep their base order.
    let mut one = Schema::default();
    one.tables.insert(t("a"), table_with(&["id"]));
    let ids = Plan::ids(&["a"], &[("a", "id")]);
    let same = Plan {
        logical: vec![row("a", "x"), row("a", "y")],
        before: one.clone(),
        after: one,
        before_ids: ids.clone(),
        after_ids: ids,
    };
    let (ops, fx, baseline) = same.analysed(ModuleEdits::InPlace);
    let g = graph(
        ops.as_slice(),
        &fx,
        &baseline,
        &ModuleDeps::new(),
        Checks::ALL,
    );
    let pairs: BTreeSet<(usize, usize)> = g.edges.iter().map(|e| (e.before, e.after)).collect();
    assert_eq!(pairs, BTreeSet::from([(0, 1)]), "{:?}", g.edges);
}

/// The routine a rebuild drops and creates again, and a step that needs the
/// new one: its `PUBLIC` execute is restated on the object it is on.
fn rebuilt_routine() -> (Operations, Vec<Effects>, Baseline) {
    let id: ModuleId = "app.f(integer)".parse().unwrap();
    let module = Module {
        kind: ModuleKind::Function,
        definition: "CREATE FUNCTION app.f(a integer) RETURNS integer AS 'SELECT a' \
                     LANGUAGE sql;"
            .into(),
        description: None,
        options: Default::default(),
    };
    let ModuleId::Routine(routine) = id.clone() else {
        unreachable!("declared as a routine")
    };
    let logical = vec![p(Change::Permission(GrantChange::PublicExecution {
        routine,
        access: pbps_model::PublicAccess::Revoked,
        origin: pbps_model::RoutineOrigin::Rebuilt,
    }))];
    let source = Origin_::Rebinding(pbps_model::resolver::Surface::Module(id.clone()));
    let ops = Operations::expanded(
        1,
        [
            (Origin::Whole(0), logical[0].clone()),
            (
                Origin::Teardown(source.clone()),
                p(Change::Module(ModuleChange::DropModule {
                    id: id.clone(),
                    kind: ModuleKind::Function,
                })),
            ),
            (
                Origin::Restoration(source),
                p(Change::Module(ModuleChange::CreateModule {
                    id: id.clone(),
                    module: Box::new(module.clone()),
                })),
            ),
        ],
        ModuleEdits::InPlace,
    );
    let mut schema = Schema::default();
    schema.modules.insert(id, module);
    let ids = IdsFile::default();
    let names = PlanNames::of(&logical, &ids).unwrap();
    let owners = PlanOwners::new(names, &ids, &ids);
    let snapshot = Snapshot {
        schema: &schema,
        ids: &ids,
    };
    let fx = ops
        .iter()
        .map(|op| effects(op, &owners, snapshot, snapshot).unwrap())
        .collect();
    (
        ops,
        fx,
        Baseline::of(snapshot, &owners).expect("read the test baseline"),
    )
}

#[test]
fn a_step_that_needs_the_rebuilt_definition_before_the_rebuild_is_refused_by_the_incarnation() {
    let (ops, fx, baseline) = rebuilt_routine();
    let none = ModuleDeps::new();
    // The teardown, the restoration, then what needs the new definition.
    assert_eq!(
        run(&ops, &fx, &baseline, &[1, 2, 0], &none, Checks::ALL),
        []
    );
    // It needs the plan's instance, and runs while the baseline's stands.
    let violations = run(&ops, &fx, &baseline, &[0, 1, 2], &none, Checks::ALL);
    assert!(
        violations.iter().any(|v| matches!(
            v,
            Violation::Unmet {
                requirement: Requirement::Is(ObjectKey::Module(_), Incarnation::Final),
                ..
            }
        )),
        "{violations:?}"
    );
    // Guard: with the two instances told apart by nothing, the baseline's
    // stands for the plan's and the negative passes wrongly.
    let ignored = Checks {
        incarnations: false,
        ..Checks::ALL
    };
    assert_eq!(run(&ops, &fx, &baseline, &[0, 1, 2], &none, ignored), []);
}

#[test]
fn the_effects_of_an_operation_read_its_own_payload_and_not_the_desired_table() {
    // A bare table the resolver splits off creates no check: the later step
    // does (DEC-1961.1). Effects are read the same way.
    let mut full = table_with(&["id"]);
    full.checks.insert(
        "k".into(),
        pbps_model::CheckConstraint {
            expression: "id > 0".into(),
        },
    );
    let mut after = Schema::default();
    after.tables.insert(t("t"), full);
    let ids = Plan::ids(&["t"], &[("t", "id")]);
    let logical = vec![p(Change::Table(TableChange::CreateTable {
        uid: uid(UidKind::Table, "t"),
        name: t("t"),
        table: Box::new(table_with(&["id"])),
        beside_default: None,
        moves_at_most: None,
    }))];
    let ops = Operations::of_plan(&logical, ModuleEdits::InPlace);
    let names = PlanNames::of(&logical, &ids).unwrap();
    let owners = PlanOwners::new(names, &ids, &ids);
    let snapshot = Snapshot {
        schema: &after,
        ids: &ids,
    };
    let op: &Operation = &ops.as_slice()[0];
    let fx = effects(op, &owners, snapshot, snapshot).unwrap();
    assert!(
        !fx.creates
            .iter()
            .any(|r| matches!(r, Resource::Object(ObjectKey::Part { .. }, _))),
        "{fx:?}"
    );
    assert!(
        fx.creates
            .iter()
            .any(|r| matches!(r, Resource::Object(ObjectKey::Table(_), Incarnation::Final)))
    );
}

#[test]
fn a_clean_order_verifies_clean() {
    let plan = create_then_add_column();
    let (ops, fx, baseline) = plan.analysed(ModuleEdits::InPlace);
    assert_eq!(
        verify(ops.as_slice(), &fx, &baseline, &ModuleDeps::new()),
        []
    );
    let _: Option<ColumnRef> = None;
}

#[test]
fn an_obligation_nothing_can_provide_is_recorded_and_does_not_fail_the_run() {
    use super::shadow::{Shadowed, Stage, Verdict, Waiver, judge};
    // The column is added to a table the baseline lacks and no operation
    // creates: the input disagrees with itself, and no order could meet it.
    let mut plan = create_then_add_column();
    plan.logical.remove(0);
    let (alone, fx, baseline) = plan.analysed(ModuleEdits::InPlace);
    let report = Shadowed::from_read_effects(vec![fx[0].clone()]).report(
        &alone,
        &baseline,
        &ModuleDeps::new(),
    );
    assert!(!report.violations.is_empty(), "the replay still sees it");
    let findings = judge(alone.as_slice(), &report, Stage::Differ);
    assert!(!findings.fails(), "{findings:?}");
    assert!(!findings.0.is_empty());
    assert!(
        findings.0.iter().all(|f| f.line.starts_with("unprovided ")
            && f.verdict == Verdict::Waived(Waiver::Unprovided)),
        "{findings:?}"
    );
}

#[test]
fn an_obligation_some_order_could_meet_but_this_one_meets_too_late_fails_the_run() {
    use super::shadow::{Shadowed, Stage, Verdict, judge};
    let plan = create_then_add_column();
    let (ops, fx, baseline) = plan.analysed(ModuleEdits::InPlace);
    let swapped = crate::order::reordered_operations(&ops, &[1, 0]);
    let report = Shadowed::from_read_effects(vec![fx[1].clone(), fx[0].clone()]).report(
        &swapped,
        &baseline,
        &ModuleDeps::new(),
    );
    let findings = judge(swapped.as_slice(), &report, Stage::Differ);
    assert!(findings.fails(), "{findings:?}");
    assert!(
        findings
            .0
            .iter()
            .any(|f| f.line.starts_with("unmet ") && f.verdict == Verdict::Fail),
        "{findings:?}"
    );
}

#[test]
fn a_dependent_that_stands_throughout_is_recorded_and_one_the_plan_removes_late_fails() {
    use super::shadow::{Shadowed, Stage, Verdict, Waiver, judge};
    // Only the parent is dropped: the child's key into it stands in the
    // baseline and nothing removes it, so no order could satisfy the drop.
    let mut standing = two_dropped_tables();
    standing.logical.remove(0);
    let (ops, fx, baseline) = standing.analysed(ModuleEdits::InPlace);
    let report = Shadowed::from_read_effects(fx).report(&ops, &baseline, &ModuleDeps::new());
    assert!(!report.violations.is_empty(), "the replay still sees it");
    let findings = judge(ops.as_slice(), &report, Stage::Differ);
    assert!(!findings.fails(), "{findings:?}");
    assert!(!findings.0.is_empty());
    assert!(
        findings.0.iter().all(|f| f.line.starts_with("unprovided ")
            && f.verdict == Verdict::Waived(Waiver::Unprovided)),
        "{findings:?}"
    );
    // The same drop with the child's own drop after it is an order that could
    // have been right.
    let both = two_dropped_tables();
    let (ops, fx, baseline) = both.analysed(ModuleEdits::InPlace);
    let swapped = crate::order::reordered_operations(&ops, &[1, 0]);
    let report = Shadowed::from_read_effects(vec![fx[1].clone(), fx[0].clone()]).report(
        &swapped,
        &baseline,
        &ModuleDeps::new(),
    );
    let findings = judge(swapped.as_slice(), &report, Stage::Differ);
    assert!(findings.fails(), "{findings:?}");
    assert!(
        findings
            .0
            .iter()
            .any(|f| f.line.starts_with("present ") && f.verdict == Verdict::Fail),
        "{findings:?}"
    );
}

#[test]
fn a_note_never_fails_the_order_check() {
    use super::shadow::{Finding, Findings, Verdict};
    let findings = Findings(vec![Finding {
        verdict: Verdict::Note,
        line: "unowned step".into(),
    }]);
    assert!(!findings.fails());
}

#[test]
fn a_failing_finding_fails_even_with_a_waiver_prefix() {
    use super::shadow::{Finding, Findings, Verdict};
    let findings = Findings(vec![Finding {
        verdict: Verdict::Fail,
        line: "unprovided prerequisite".into(),
    }]);
    assert!(findings.fails());
}

/// `t` with `id` and one more column, the plan renaming it from `a` to `b`;
/// the column keeps its identity across the two names.
fn renamed_default(after_default: Option<&str>) -> Plan {
    use pbps_model::ValueSource;
    let table = |name: &str, default: Option<&str>| {
        let mut table = table_with(&["id"]);
        let mut column = Column::new(int());
        if let Some(text) = default {
            column.value_source = ValueSource::Default(text.into());
        }
        table.columns.insert(name.into(), column);
        table
    };
    let (mut before, mut after) = (Schema::default(), Schema::default());
    before.tables.insert(t("t"), table("a", Some("1")));
    after.tables.insert(t("t"), table("b", after_default));
    let moved = uid(UidKind::Column, "t.a");
    let named = |column: &str| {
        let mut ids = Plan::ids(&["t"], &[("t", "id")]);
        ids.columns.insert(moved.clone(), t("t").column(column));
        ids
    };
    Plan {
        logical: vec![
            p(Change::Column(ColumnChange::RenameColumn {
                uid: moved.clone(),
                table: t("t"),
                from: "a".into(),
                to: "b".into(),
                table_was: None,
            })),
            row("t", "1"),
        ],
        before,
        after,
        before_ids: named("a"),
        after_ids: named("b"),
    }
}

#[test]
fn a_renamed_column_keeps_its_default_so_a_row_insert_waits_for_nothing() {
    let default_must_go = |plan: &Plan| {
        let (_, fx, _) = plan.analysed(ModuleEdits::InPlace);
        fx[1]
            .requires
            .iter()
            .any(|r| matches!(r, Requirement::Absent(ObjectKey::Default(_))))
    };
    assert!(!default_must_go(&renamed_default(Some("1"))));
    // Negative: the same rename that also drops the default does make the
    // row wait for the drop.
    assert!(default_must_go(&renamed_default(None)));
}

/// `par` with a partition `pt` attached in the plan, whose own default and
/// NOT NULL on `note` are then set: ops 0 (attach), 1 (default), 2 (NOT NULL).
fn attached_partition() -> Plan {
    use pbps_model::{PartitionBound, PartitionColumn, PartitionOf};
    let mut before = Schema::default();
    before.tables.insert(t("par"), table_with(&["id", "note"]));
    before.tables.insert(t("pt"), table_with(&["id", "note"]));
    let mut member = table_with(&[]);
    member.partition_of = Some(PartitionOf {
        parent: t("par"),
        bound: PartitionBound::Default,
        columns: [(
            "note".into(),
            PartitionColumn {
                default: Some("5".into()),
                not_null: true,
            },
        )]
        .into_iter()
        .collect(),
    });
    let mut after = Schema::default();
    after.tables.insert(t("par"), table_with(&["id", "note"]));
    after.tables.insert(t("pt"), member.clone());
    let pt = uid(UidKind::Table, "pt");
    Plan {
        logical: vec![
            p(Change::Partition(PartitionChange::AttachPartition {
                uid: pt.clone(),
                table: t("pt"),
                parent: t("par"),
                bound: PartitionBound::Default,
                key: Vec::new(),
                shape: Box::new(member),
                rehearsal: None,
            })),
            p(Change::Partition(PartitionChange::SetPartitionDefault {
                uid: pt.clone(),
                table: t("pt"),
                parent: t("par"),
                column: "note".into(),
                from: None,
                to: Some("5".into()),
                fallback: None,
            })),
            p(Change::Partition(PartitionChange::SetPartitionNotNull {
                uid: pt,
                table: t("pt"),
                column: "note".into(),
                not_null: true,
            })),
        ],
        before,
        after,
        before_ids: Plan::ids(
            &["par", "pt"],
            &[("par", "id"), ("par", "note"), ("pt", "id"), ("pt", "note")],
        ),
        after_ids: Plan::ids(&["par", "pt"], &[("par", "id"), ("par", "note")]),
    }
}

#[test]
fn a_partitions_default_and_not_null_on_one_column_do_not_order_each_other() {
    let plan = attached_partition();
    let (ops, fx, baseline) = plan.analysed(ModuleEdits::InPlace);
    let none = ModuleDeps::new();
    let g = graph(ops.as_slice(), &fx, &baseline, &none, Checks::ALL);
    assert!(
        !g.edges
            .iter()
            .any(|e| (e.before, e.after) == (1, 2) || (e.before, e.after) == (2, 1)),
        "{:?}",
        g.edges
    );
    for order in [[0, 1, 2], [0, 2, 1]] {
        assert_eq!(
            run(&ops, &fx, &baseline, &order, &none, Checks::ALL),
            [],
            "{order:?}"
        );
    }
    // Negative: the entry they both address is the attach's, and a step that
    // runs before it is still refused.
    let early = run(&ops, &fx, &baseline, &[2, 0, 1], &none, Checks::ALL);
    assert!(
        early.iter().any(|v| matches!(
            v,
            Violation::Edge { before, after, edge }
                if before.source() == 0
                    && after.source() == 2
                    && matches!(edge.because, Because::Creates(ObjectKey::Column(_)))
        )),
        "{early:?}"
    );
}

#[test]
fn a_column_gaining_a_default_and_a_deprecation_runs_them_in_either_order() {
    let mut x = Column::new(int());
    x.value_source = pbps_model::ValueSource::Default("1".into());
    let mut table = table_with(&[]);
    table.columns.insert("x".into(), x);
    let mut after = Schema::default();
    after.tables.insert(t("t"), table.clone());
    let bare = Table {
        columns: [("x".into(), Column::new(int()))].into_iter().collect(),
        ..Table::default()
    };
    let (tid, cid) = (uid(UidKind::Table, "t"), uid(UidKind::Column, "t.x"));
    let plan = Plan {
        logical: vec![
            p(Change::Table(TableChange::CreateTable {
                uid: tid,
                name: t("t"),
                table: Box::new(bare),
                beside_default: None,
                moves_at_most: None,
            })),
            p(Change::Column(ColumnChange::AlterColumnDefault {
                uid: cid.clone(),
                column: t("t").column("x"),
                from: None,
                to: Some("1".into()),
            })),
            p(Change::Column(ColumnChange::SetColumnDeprecated {
                uid: cid,
                column: t("t").column("x"),
                reason: Some("old".into()),
            })),
        ],
        before: Schema::default(),
        after,
        before_ids: IdsFile::default(),
        after_ids: Plan::ids(&["t"], &[("t", "x")]),
    };
    let (ops, fx, baseline) = plan.analysed(ModuleEdits::InPlace);
    let none = ModuleDeps::new();
    for order in [[0, 1, 2], [0, 2, 1]] {
        assert_eq!(
            run(&ops, &fx, &baseline, &order, &none, Checks::ALL),
            [],
            "{order:?}"
        );
    }
    // Negative: the deprecation still waits for the column to exist.
    assert!(!run(&ops, &fx, &baseline, &[2, 0, 1], &none, Checks::ALL).is_empty());
}

#[test]
fn a_new_replica_identity_index_does_not_order_the_old_one_s_parameter_change() {
    use pbps_model::IndexPart;
    use pbps_model::{Index, IndexColumn, IndexKey, IndexMethod, ReplicaIdentity};
    let index = || Index {
        columns: vec![IndexColumn {
            key: IndexKey::Column("a".into()),
            descending: false,
            opclass: None,
            collation: None,
            opclass_parameters: Default::default(),
        }],
        include: vec![],
        unique: true,
        filter: None,
        method: IndexMethod::Btree,
        storage_parameters: Default::default(),
        filegroup: None,
    };
    let mut was = table_with(&["a"]);
    was.indexes.insert("ix_old".into(), index());
    was.replica_identity = Some(ReplicaIdentity::Index("ix_old".into()));
    let mut will = was.clone();
    will.indexes.insert("ix_new".into(), index());
    will.replica_identity = Some(ReplicaIdentity::Index("ix_new".into()));
    let (mut before, mut after) = (Schema::default(), Schema::default());
    before.tables.insert(t("t"), was);
    after.tables.insert(t("t"), will);
    let plan = Plan {
        logical: vec![
            p(Change::Index(IndexChange::SetIndexStorageParameters {
                table: t("t"),
                target: IndexPart::Index("ix_old".into()),
                method: IndexMethod::Btree,
                set: [("fillfactor".to_owned(), "70".to_owned())]
                    .into_iter()
                    .collect(),
                reset: Default::default(),
            })),
            p(Change::Index(IndexChange::AddIndex {
                table: t("t"),
                name: "ix_new".into(),
                index: Box::new(index()),
                clustered: false,
                rehearsal: None,
            })),
            p(Change::TableProperty(
                TablePropertyChange::SetReplicaIdentity {
                    uid: uid(UidKind::Table, "t"),
                    table: t("t"),
                    to: Some(ReplicaIdentity::Index("ix_new".into())),
                },
            )),
        ],
        before,
        after,
        before_ids: Plan::ids(&["t"], &[("t", "a")]),
        after_ids: Plan::ids(&["t"], &[("t", "a")]),
    };
    let (ops, fx, baseline) = plan.analysed(ModuleEdits::InPlace);
    let none = ModuleDeps::new();
    for order in [[0, 1, 2], [1, 2, 0], [1, 0, 2]] {
        assert_eq!(
            run(&ops, &fx, &baseline, &order, &none, Checks::ALL),
            [],
            "{order:?}"
        );
    }
    // Negative: the switch to the new index still follows its creation.
    assert!(!run(&ops, &fx, &baseline, &[2, 1, 0], &none, Checks::ALL).is_empty());
}

#[test]
fn a_diagnostic_is_cut_inside_no_character() {
    // "é" is two bytes: byte 3 of "aaé" falls inside it.
    for max in 0..8 {
        let mut text = "aaéé".to_owned();
        super::shadow::clip(&mut text, max);
        assert!(
            text.len() <= max && "aaéé".starts_with(&text),
            "{max}: {text}"
        );
    }
    let mut short = "ab".to_owned();
    super::shadow::clip(&mut short, 10);
    assert_eq!(short, "ab");
}

#[test]
fn a_replica_identity_moves_to_a_standing_index_before_the_old_one_is_dropped() {
    use pbps_model::{Index, IndexColumn, IndexKey, IndexMethod, ReplicaIdentity};
    let index = || Index {
        columns: vec![IndexColumn {
            key: IndexKey::Column("a".into()),
            descending: false,
            opclass: None,
            collation: None,
            opclass_parameters: Default::default(),
        }],
        include: vec![],
        unique: true,
        filter: None,
        method: IndexMethod::Btree,
        storage_parameters: Default::default(),
        filegroup: None,
    };
    let mut was = table_with(&[]);
    let mut a = Column::new(int());
    a.nullable = false;
    was.columns.insert("a".into(), a);
    was.indexes.insert("ix_old".into(), index());
    was.indexes.insert("ix_new".into(), index());
    was.replica_identity = Some(ReplicaIdentity::Index("ix_old".into()));
    let mut will = was.clone();
    will.indexes.remove("ix_old");
    will.replica_identity = Some(ReplicaIdentity::Index("ix_new".into()));
    let (mut before, mut after) = (Schema::default(), Schema::default());
    before.tables.insert(t("t"), was);
    after.tables.insert(t("t"), will);
    let plan = Plan {
        logical: vec![
            p(Change::TableProperty(
                TablePropertyChange::SetReplicaIdentity {
                    uid: uid(UidKind::Table, "t"),
                    table: t("t"),
                    to: Some(ReplicaIdentity::Index("ix_new".into())),
                },
            )),
            p(Change::Index(IndexChange::DropIndex {
                table: t("t"),
                name: "ix_old".into(),
            })),
        ],
        before,
        after,
        before_ids: Plan::ids(&["t"], &[("t", "a")]),
        after_ids: Plan::ids(&["t"], &[("t", "a")]),
    };
    let (ops, fx, baseline) = plan.analysed(ModuleEdits::InPlace);
    let none = ModuleDeps::new();
    assert_eq!(run(&ops, &fx, &baseline, &[0, 1], &none, Checks::ALL), []);
    // Negative: the old index is dropped under the identity that still
    // binds it.
    assert!(!run(&ops, &fx, &baseline, &[1, 0], &none, Checks::ALL).is_empty());
}

fn permissions() -> std::collections::BTreeSet<pbps_model::Permission> {
    Default::default()
}

#[test]
fn a_revoke_reads_the_module_that_stands_so_it_may_precede_an_in_place_alteration() {
    let (id, module) = view("v");
    let mut changed = module.clone();
    changed.definition = "SELECT 2 AS id".into();
    let (mut before, mut after) = (Schema::default(), Schema::default());
    before.modules.insert(id.clone(), module);
    after.modules.insert(id.clone(), changed.clone());
    let plan = Plan {
        logical: vec![
            p(Change::Permission(GrantChange::Revoke {
                role: "r".into(),
                target: pbps_model::GrantTarget::Object(t("v")),
                permissions: permissions(),
            })),
            p(Change::Module(ModuleChange::AlterModule {
                id,
                module: Box::new(changed),
            })),
        ],
        before,
        after,
        before_ids: IdsFile::default(),
        after_ids: IdsFile::default(),
    };
    let none = ModuleDeps::new();
    let (ops, fx, baseline) = plan.analysed(ModuleEdits::InPlace);
    for order in [[0, 1], [1, 0]] {
        assert_eq!(
            run(&ops, &fx, &baseline, &order, &none, Checks::ALL),
            [],
            "{order:?}"
        );
    }
    // Negative: a module the plan drops is gone before a revoke that runs
    // after it.
    let (id, module) = view("v");
    let mut before = Schema::default();
    before.modules.insert(id.clone(), module);
    let dropped = Plan {
        logical: vec![
            p(Change::Permission(GrantChange::Revoke {
                role: "r".into(),
                target: pbps_model::GrantTarget::Object(t("v")),
                permissions: permissions(),
            })),
            p(Change::Module(ModuleChange::DropModule {
                id,
                kind: ModuleKind::View,
            })),
        ],
        before,
        after: Schema::default(),
        before_ids: IdsFile::default(),
        after_ids: IdsFile::default(),
    };
    let (ops, fx, baseline) = dropped.analysed(ModuleEdits::InPlace);
    assert_eq!(run(&ops, &fx, &baseline, &[0, 1], &none, Checks::ALL), []);
    assert!(!run(&ops, &fx, &baseline, &[1, 0], &none, Checks::ALL).is_empty());
}

/// `c(id, pid)` keyed by `id`, optionally with `pid -> id` on itself.
fn self_referencing(with_key: bool) -> Table {
    let mut table = table_with(&["id", "pid"]);
    table.primary_key = Some(pbps_model::PrimaryKey {
        name: None,
        columns: vec!["id".into()],
        storage_parameters: Default::default(),
        filegroup: None,
    });
    if with_key {
        table.foreign_keys.insert(
            "fk".into(),
            ForeignKey {
                columns: vec!["pid".into()],
                references_table: t("c"),
                references_columns: vec!["id".into()],
                on_delete: ReferentialAction::default(),
                on_update: ReferentialAction::default(),
            },
        );
    }
    table
}

fn child_row(id: i64, parent: Option<i64>) -> PlannedChange {
    p(Change::Row(RowChange::InsertRow {
        table: t("c"),
        key_column: "id".into(),
        identity_key: false,
        key: RowKey::from(id.to_string().as_str()),
        row: [
            ("id".into(), Value::Int(id)),
            ("pid".into(), parent.map_or(Value::Null, Value::Int)),
        ]
        .into_iter()
        .collect::<Row>(),
        defaults: Default::default(),
        types: Default::default(),
    }))
}

fn rows_of_c(before_key: bool, after_key: bool, logical: Vec<PlannedChange>) -> Plan {
    let (mut before, mut after) = (Schema::default(), Schema::default());
    before.tables.insert(t("c"), self_referencing(before_key));
    after.tables.insert(t("c"), self_referencing(after_key));
    let ids = Plan::ids(&["c"], &[("c", "id"), ("c", "pid")]);
    Plan {
        logical,
        before,
        after,
        before_ids: ids.clone(),
        after_ids: ids,
    }
}

#[test]
fn rows_wait_only_for_a_key_that_stands_when_they_are_written() {
    let none = ModuleDeps::new();
    let rows = |child: i64, parent: i64| {
        vec![
            plain_row("c", child, &[("pid", 1)]),
            plain_row("p", parent, &[]),
        ]
    };
    // The key is added after the rows it checks: the child first, as the
    // ids give it, is the order that works.
    let mut added = parent_and_child(
        &["id"],
        &[],
        &["id", "pid"],
        reference(&["pid"], &["id"]),
        rows(1, 1),
    );
    added
        .before
        .tables
        .get_mut(&t("c"))
        .unwrap()
        .foreign_keys
        .clear();
    added
        .logical
        .push(p(Change::Constraint(ConstraintChange::AddForeignKey {
            table: t("c"),
            name: "fk".into(),
            constraint: Box::new(reference(&["pid"], &["id"])),
        })));
    let (ops, fx, baseline) = added.analysed(ModuleEdits::InPlace);
    assert_eq!(
        run(&ops, &fx, &baseline, &[0, 1, 2], &none, Checks::ALL),
        []
    );
    // Negative: a key that stands throughout wants the parent's rows first.
    let stands = parent_and_child(
        &["id"],
        &[],
        &["id", "pid"],
        reference(&["pid"], &["id"]),
        rows(1, 1),
    );
    let (ops, fx, baseline) = stands.analysed(ModuleEdits::InPlace);
    assert!(
        run(&ops, &fx, &baseline, &[0, 1], &none, Checks::ALL)
            .iter()
            .any(|v| matches!(v, Violation::Edge { .. }))
    );
    assert_eq!(run(&ops, &fx, &baseline, &[1, 0], &none, Checks::ALL), []);
    // Negative: one the plan drops is gone before the rows.
    let mut dropped = parent_and_child(
        &["id"],
        &[],
        &["id", "pid"],
        reference(&["pid"], &["id"]),
        rows(1, 1),
    );
    dropped
        .after
        .tables
        .get_mut(&t("c"))
        .unwrap()
        .foreign_keys
        .clear();
    dropped.logical.insert(
        0,
        p(Change::Constraint(ConstraintChange::DropForeignKey {
            table: t("c"),
            name: "fk".into(),
        })),
    );
    let (ops, fx, baseline) = dropped.analysed(ModuleEdits::InPlace);
    assert_eq!(
        run(&ops, &fx, &baseline, &[0, 1, 2], &none, Checks::ALL),
        []
    );
}

#[test]
fn the_rows_of_a_table_referencing_itself_keep_the_order_given() {
    // A table in a cycle of one: its rows are left in the order given, as the
    // differ leaves them (`supply_order`), and draw no edge between them but
    // the write order of one table.
    let mut table = self_referencing(false);
    table.columns.insert("code".into(), Column::new(int()));
    table.unique.insert(
        "uq_code".into(),
        pbps_model::UniqueConstraint {
            columns: vec!["code".into()],
            storage_parameters: Default::default(),
            filegroup: None,
        },
    );
    table.foreign_keys.insert(
        "fk".into(),
        ForeignKey {
            columns: vec!["pid".into()],
            references_table: t("c"),
            references_columns: vec!["code".into()],
            on_delete: ReferentialAction::default(),
            on_update: ReferentialAction::default(),
        },
    );
    let (mut before, mut after) = (Schema::default(), Schema::default());
    before.tables.insert(t("c"), table.clone());
    after.tables.insert(t("c"), table);
    let ids = Plan::ids(&["c"], &[("c", "id"), ("c", "pid"), ("c", "code")]);
    let plan = Plan {
        logical: vec![child_row(1, Some(2)), child_row(2, None)],
        before,
        after,
        before_ids: ids.clone(),
        after_ids: ids,
    };
    let (ops, fx, baseline) = plan.analysed(ModuleEdits::InPlace);
    assert_eq!(
        run(
            &ops,
            &fx,
            &baseline,
            &[0, 1],
            &ModuleDeps::new(),
            Checks::ALL
        ),
        []
    );
    let g = graph(
        ops.as_slice(),
        &fx,
        &baseline,
        &ModuleDeps::new(),
        Checks::ALL,
    );
    assert!(!g.has_cycle(ops.len()), "{:?}", g.edges);
}

#[test]
fn a_replica_identity_target_made_usable_by_the_plan_is_switched_to_last() {
    use pbps_model::{Index, IndexColumn, IndexKey, IndexMethod, ReplicaIdentity};
    let index = |column: &str| Index {
        columns: vec![IndexColumn {
            key: IndexKey::Column(column.into()),
            descending: false,
            opclass: None,
            collation: None,
            opclass_parameters: Default::default(),
        }],
        include: vec![],
        unique: true,
        filter: None,
        method: IndexMethod::Btree,
        storage_parameters: Default::default(),
        filegroup: None,
    };
    let nullable = |not_null: bool| {
        let mut table = table_with(&[]);
        let mut a = Column::new(int());
        a.nullable = !not_null;
        let mut b = Column::new(int());
        b.nullable = false;
        table.columns.insert("a".into(), a);
        table.columns.insert("b".into(), b);
        table.indexes.insert("ix_new".into(), index("a"));
        table
    };
    let mut was = nullable(false);
    was.indexes.insert("ix_old".into(), index("b"));
    was.replica_identity = Some(ReplicaIdentity::Index("ix_old".into()));
    let mut will = nullable(true);
    will.replica_identity = Some(ReplicaIdentity::Index("ix_new".into()));
    let (mut before, mut after) = (Schema::default(), Schema::default());
    before.tables.insert(t("t"), was);
    after.tables.insert(t("t"), will);
    let tid = uid(UidKind::Table, "t");
    let switch = |to| {
        p(Change::TableProperty(
            TablePropertyChange::SetReplicaIdentity {
                uid: tid.clone(),
                table: t("t"),
                to: Some(to),
            },
        ))
    };
    let plan = Plan {
        // The differ's order: FULL, drop the old index, tighten, then switch.
        logical: vec![
            switch(ReplicaIdentity::Full),
            p(Change::Index(IndexChange::DropIndex {
                table: t("t"),
                name: "ix_old".into(),
            })),
            p(Change::Column(ColumnChange::AlterColumnNullability {
                uid: uid(UidKind::Column, "t.a"),
                column: t("t").column("a"),
                ty: int(),
                to_nullable: false,
                collation: None,
                through_external_partitions: false,
            })),
            switch(ReplicaIdentity::Index("ix_new".into())),
        ],
        before,
        after,
        before_ids: Plan::ids(&["t"], &[("t", "a"), ("t", "b")]),
        after_ids: Plan::ids(&["t"], &[("t", "a"), ("t", "b")]),
    };
    let (ops, fx, baseline) = plan.analysed(ModuleEdits::InPlace);
    assert_eq!(
        run(
            &ops,
            &fx,
            &baseline,
            &[0, 1, 2, 3],
            &ModuleDeps::new(),
            Checks::ALL
        ),
        []
    );
    // Negative (#1998 item 4): switched before the tightening, the identity
    // would select an index over a nullable column.
    assert!(
        !run(
            &ops,
            &fx,
            &baseline,
            &[0, 1, 3, 2],
            &ModuleDeps::new(),
            Checks::ALL
        )
        .is_empty()
    );
}

/// `t(id, n)` keyed by `id`, `n` nullable before and NOT NULL after.
fn tightened_column(logical: Vec<PlannedChange>) -> Plan {
    let table = |nullable: bool| {
        let mut table = table_with(&["id"]);
        let mut n = Column::new(int());
        n.nullable = nullable;
        table.columns.insert("n".into(), n);
        table.primary_key = Some(pbps_model::PrimaryKey {
            name: None,
            columns: vec!["id".into()],
            storage_parameters: Default::default(),
            filegroup: None,
        });
        table
    };
    let (mut before, mut after) = (Schema::default(), Schema::default());
    before.tables.insert(t("t"), table(true));
    after.tables.insert(t("t"), table(false));
    let ids = Plan::ids(&["t"], &[("t", "id"), ("t", "n")]);
    Plan {
        logical,
        before,
        after,
        before_ids: ids.clone(),
        after_ids: ids,
    }
}

fn tighten() -> PlannedChange {
    p(Change::Column(ColumnChange::AlterColumnNullability {
        uid: uid(UidKind::Column, "t.n"),
        column: t("t").column("n"),
        ty: int(),
        to_nullable: false,
        collation: None,
        through_external_partitions: false,
    }))
}

#[test]
fn a_tightening_followed_by_a_non_null_write_is_a_valid_order() {
    let insert = p(Change::Row(RowChange::InsertRow {
        table: t("t"),
        key_column: "id".into(),
        identity_key: false,
        key: RowKey::from("1"),
        row: [("id".into(), Value::Int(1)), ("n".into(), Value::Int(5))]
            .into_iter()
            .collect::<Row>(),
        defaults: Default::default(),
        types: Default::default(),
    }));
    let plan = tightened_column(vec![tighten(), insert]);
    let (ops, fx, baseline) = plan.analysed(ModuleEdits::InPlace);
    assert_eq!(
        run(
            &ops,
            &fx,
            &baseline,
            &[0, 1],
            &ModuleDeps::new(),
            Checks::ALL
        ),
        []
    );
}

#[test]
fn a_recomputed_expression_runs_before_the_tightening_that_would_refuse_its_nulls() {
    let recompute = p(Change::Column(ColumnChange::AlterColumnExpression {
        uid: uid(UidKind::Column, "t.n"),
        column: t("t").column("n"),
        from: "1".into(),
        to: "2".into(),
    }));
    let plan = tightened_column(vec![recompute, tighten()]);
    let (ops, fx, baseline) = plan.analysed(ModuleEdits::InPlace);
    let none = ModuleDeps::new();
    assert_eq!(run(&ops, &fx, &baseline, &[0, 1], &none, Checks::ALL), []);
    assert!(!run(&ops, &fx, &baseline, &[1, 0], &none, Checks::ALL).is_empty());
}

#[test]
fn a_long_chain_of_annotated_modules_is_ordered_without_scanning_every_pair() {
    let n = 800;
    let modules: Vec<(ModuleId, Module)> = (0..n).map(|i| view(&format!("v{i}"))).collect();
    let logical: Vec<PlannedChange> = modules
        .iter()
        .map(|(id, module)| {
            p(Change::Module(ModuleChange::CreateModule {
                id: id.clone(),
                module: Box::new(module.clone()),
            }))
        })
        .collect();
    let declared: ModuleDeps = (1..n)
        .map(|i| {
            (
                modules[i].0.clone(),
                BTreeSet::from([modules[i - 1].0.clone()]),
            )
        })
        .collect();
    let plan = Plan {
        logical,
        before: Schema::default(),
        after: Schema::default(),
        before_ids: IdsFile::default(),
        after_ids: IdsFile::default(),
    };
    let (ops, fx, baseline) = plan.analysed(ModuleEdits::InPlace);
    let order: Vec<usize> = (0..n).collect();
    assert_eq!(
        run(&ops, &fx, &baseline, &order, &declared, Checks::ALL),
        []
    );
    // Negative: the chain still orders, reversed.
    let reversed: Vec<usize> = (0..n).rev().collect();
    assert!(!run(&ops, &fx, &baseline, &reversed, &declared, Checks::ALL).is_empty());
}

/// `t(a)` with a computed column `c` over `a`, a view `v`, and a plan that
/// drops `c` and then does `second`, whose requirement that `c` is gone is
/// added by hand (the SQL Server effects are in another crate).
fn computed_then(second: Change, id: Option<ModuleId>) -> (Operations, Vec<Effects>, Baseline) {
    use pbps_model::ComputedColumn;
    use pbps_model::operation::PartKey;
    let computed = ComputedColumn {
        expression: "[a]*2".into(),
        persisted: false,
        not_null: false,
    };
    let mut table = table_with(&["a"]);
    table.computed.insert("c".into(), computed.clone());
    let mut before = Schema::default();
    before.tables.insert(t("t"), table);
    if let Some(id) = &id {
        before.modules.insert(id.clone(), view("v").1);
    }
    let mut after = Schema::default();
    after.tables.insert(t("t"), table_with(&["a"]));
    if let Some(id) = &id {
        after.modules.insert(id.clone(), view("v").1);
    }
    let plan = Plan {
        logical: vec![
            p(Change::Column(ColumnChange::DropComputedColumn {
                table: t("t"),
                name: "c".into(),
                computed,
            })),
            p(second),
        ],
        before,
        after,
        before_ids: Plan::ids(&["t"], &[("t", "a")]),
        after_ids: Plan::ids(&["t"], &[]),
    };
    let (ops, mut fx, baseline) = plan.analysed(ModuleEdits::InPlace);
    let names = PlanNames::of(&plan.logical, &plan.after_ids).unwrap();
    let owners = PlanOwners::new(names, &plan.before_ids, &plan.after_ids);
    let snapshot = Snapshot {
        schema: &plan.before,
        ids: &plan.before_ids,
    };
    let key = pbps_model::operation::base_table_named(&owners, snapshot, &t("t"))
        .unwrap()
        .unwrap()
        .part(PartKey::Computed("c".into()));
    fx[1].requires.push(Requirement::Absent(key));
    (ops, fx, baseline)
}

#[test]
fn a_function_change_ahead_of_a_computed_column_is_connected_and_a_column_change_is_not() {
    use super::shadow::{Shadowed, Stage, Verdict, Waiver, judge};
    let judged_at = |stage: Stage,
                     ops: &Operations,
                     fx: &[Effects],
                     baseline: &Baseline,
                     order: &[usize]| {
        let reordered = crate::order::reordered_operations(ops, order);
        let effects: Vec<Effects> = order.iter().map(|&i| fx[i].clone()).collect();
        let report =
            Shadowed::from_read_effects(effects).report(&reordered, baseline, &ModuleDeps::new());
        judge(reordered.as_slice(), &report, stage)
    };
    let judged = |ops: &Operations, fx: &[Effects], baseline: &Baseline, order: &[usize]| {
        judged_at(Stage::Differ, ops, fx, baseline, order)
    };
    // The function's alteration ahead of the column's drop: the connected
    // pass moves it, so it is recorded and does not fail.
    let (id, module) = view("v");
    let (ops, fx, baseline) = computed_then(
        Change::Module(ModuleChange::AlterModule {
            id: id.clone(),
            module: Box::new(module),
        }),
        Some(id),
    );
    let findings = judged(&ops, &fx, &baseline, &[1, 0]);
    assert!(!findings.fails(), "{findings:?}");
    assert!(
        findings
            .0
            .iter()
            .any(|f| f.line.starts_with("connected ")
                && f.verdict == Verdict::Waived(Waiver::Connected)),
        "{findings:?}"
    );
    // Negative: on the order that runs nothing moves it afterwards, so the
    // same order fails there.
    let findings = judged_at(Stage::Final, &ops, &fx, &baseline, &[1, 0]);
    assert!(findings.fails(), "{findings:?}");
    assert!(
        findings
            .0
            .iter()
            .all(|f| !f.line.starts_with("connected ") && f.verdict == Verdict::Fail),
        "{findings:?}"
    );
    // Negative: the same requirement on a column drop is an order the
    // differ itself makes, and fails.
    let (ops, fx, baseline) = computed_then(
        Change::Column(ColumnChange::DropColumn {
            uid: uid(UidKind::Column, "t.a"),
            column: t("t").column("a"),
        }),
        None,
    );
    let findings = judged(&ops, &fx, &baseline, &[1, 0]);
    assert!(findings.fails(), "{findings:?}");
    assert!(
        findings
            .0
            .iter()
            .any(|f| f.line.starts_with("present ") && f.verdict == Verdict::Fail),
        "{findings:?}"
    );
}

fn update_pid(id: i64, parent: i64) -> PlannedChange {
    use pbps_model::Cell;
    p(Change::Row(RowChange::UpdateRow {
        table: t("c"),
        key_column: "id".into(),
        key: RowKey::from(id.to_string().as_str()),
        columns: [(
            "pid".into(),
            (Cell::Value(Value::Null), Cell::Value(Value::Int(parent))),
        )]
        .into_iter()
        .collect(),
        unchanged: Default::default(),
        types: Default::default(),
        after_types: Default::default(),
        key_type: Default::default(),
    }))
}

#[test]
fn two_standing_rows_updated_to_reference_each_other_are_not_a_cycle() {
    let plan = rows_of_c(true, true, vec![update_pid(1, 2), update_pid(2, 1)]);
    let (ops, fx, baseline) = plan.analysed(ModuleEdits::InPlace);
    let none = ModuleDeps::new();
    let g = graph(ops.as_slice(), &fx, &baseline, &none, Checks::ALL);
    assert!(!g.has_cycle(2), "{:?}", g.edges);
    assert_eq!(run(&ops, &fx, &baseline, &[0, 1], &none, Checks::ALL), []);
    // Negative: an update of a row the plan inserts still follows the insert.
    let plan = rows_of_c(true, true, vec![child_row(1, None), update_pid(1, 1)]);
    let (ops, fx, baseline) = plan.analysed(ModuleEdits::InPlace);
    assert_eq!(run(&ops, &fx, &baseline, &[0, 1], &none, Checks::ALL), []);
    assert!(!run(&ops, &fx, &baseline, &[1, 0], &none, Checks::ALL).is_empty());
}

#[test]
fn a_primary_key_over_a_column_the_plan_tightens_follows_the_tightening() {
    let mut was = table_with(&["id"]);
    let mut n = Column::new(int());
    n.nullable = true;
    was.columns.insert("n".into(), n);
    let mut will = was.clone();
    will.columns.get_mut("n").unwrap().nullable = false;
    will.primary_key = Some(pbps_model::PrimaryKey {
        name: None,
        columns: vec!["n".into()],
        storage_parameters: Default::default(),
        filegroup: None,
    });
    let (mut before, mut after) = (Schema::default(), Schema::default());
    before.tables.insert(t("t"), was);
    after.tables.insert(t("t"), will.clone());
    let ids = Plan::ids(&["t"], &[("t", "id"), ("t", "n")]);
    let plan = Plan {
        logical: vec![
            tighten(),
            p(Change::Constraint(ConstraintChange::SetPrimaryKey {
                table: t("t"),
                from: None,
                to: will.primary_key,
                nonclustered: false,
            })),
        ],
        before,
        after,
        before_ids: ids.clone(),
        after_ids: ids,
    };
    let (ops, fx, baseline) = plan.analysed(ModuleEdits::InPlace);
    let none = ModuleDeps::new();
    assert_eq!(run(&ops, &fx, &baseline, &[0, 1], &none, Checks::ALL), []);
    assert!(!run(&ops, &fx, &baseline, &[1, 0], &none, Checks::ALL).is_empty());
}

#[test]
fn a_report_that_cannot_be_written_is_an_error_and_not_an_empty_report() {
    let dir = std::env::temp_dir().join(format!("pbps-shadow-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    // A directory is not a file the report can be appended to.
    assert!(super::shadow::write_report(&dir, "line\n").is_err());
    let file = dir.join("report.log");
    super::shadow::write_report(&file, "a\n").unwrap();
    super::shadow::write_report(&file, "b\n").unwrap();
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "a\nb\n");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_dropped_column_takes_its_default_with_it_so_a_later_insert_is_valid() {
    use pbps_model::ValueSource;
    let mut was = table_with(&["id"]);
    let mut d = Column::new(int());
    d.value_source = ValueSource::Default("1".into());
    was.columns.insert("d".into(), d);
    let (mut before, mut after) = (Schema::default(), Schema::default());
    before.tables.insert(t("t"), was);
    after.tables.insert(t("t"), table_with(&["id"]));
    let insert = p(Change::Row(RowChange::InsertRow {
        table: t("t"),
        key_column: "id".into(),
        identity_key: false,
        key: RowKey::from("1"),
        row: [("id".into(), Value::Int(1))].into_iter().collect::<Row>(),
        defaults: Default::default(),
        types: Default::default(),
    }));
    let plan = Plan {
        logical: vec![
            p(Change::Column(ColumnChange::DropColumn {
                uid: uid(UidKind::Column, "t.d"),
                column: t("t").column("d"),
            })),
            insert,
        ],
        before,
        after,
        before_ids: Plan::ids(&["t"], &[("t", "id"), ("t", "d")]),
        after_ids: Plan::ids(&["t"], &[("t", "id")]),
    };
    let (ops, fx, baseline) = plan.analysed(ModuleEdits::InPlace);
    let none = ModuleDeps::new();
    assert_eq!(run(&ops, &fx, &baseline, &[0, 1], &none, Checks::ALL), []);
    // Negative: the insert before the drop would take the column's default.
    assert!(!run(&ops, &fx, &baseline, &[1, 0], &none, Checks::ALL).is_empty());
}

#[test]
fn the_scheduled_observer_accepts_the_right_order_and_refuses_a_wrong_one() {
    use super::shadow::{Stage, observe_scheduled};
    // The observer panics on a violation unless a shadow file collects them,
    // so the property is only observable without one.
    if std::env::var_os("PBPS_ORDER_SHADOW").is_some() {
        return;
    }
    let plan = two_dropped_tables();
    let run = |order: &[usize], stage: Stage| {
        let changes = pbps_model::ChangeSet {
            changes: order.iter().map(|&i| plan.logical[i].clone()).collect(),
        };
        std::panic::catch_unwind(|| {
            observe_scheduled(
                crate::Side {
                    schema: &plan.before,
                    ids: &plan.before_ids,
                },
                crate::Side {
                    schema: &plan.after,
                    ids: &plan.after_ids,
                },
                &pbps_dialect::MinimalDialect,
                &ModuleDeps::new(),
                &changes,
                stage,
                None,
                &Default::default(),
            )
            .expect("read the observed baseline");
        })
        .is_ok()
    };
    assert!(run(&[0, 1], Stage::Final), "the child first is accepted");
    assert!(run(&[0, 1], Stage::Differ));
    assert!(!run(&[1, 0], Stage::Final), "the parent first is refused");
    assert!(!run(&[1, 0], Stage::Differ));
}

/// `t.id` retyped to `bigint` and its numbering source changed from `from`
/// to `to`, the numbering listed first.
fn numbered_and_retyped(from: pbps_model::ValueSource, to: pbps_model::ValueSource) -> Plan {
    let table = |source: pbps_model::ValueSource, ty: &str| {
        let mut table = Table::default();
        let mut column = Column::new(ty.parse().unwrap());
        column.nullable = false;
        column.value_source = source;
        table.columns.insert("id".into(), column);
        table
    };
    let (mut before, mut after) = (Schema::default(), Schema::default());
    before.tables.insert(t("t"), table(from.clone(), "int"));
    after.tables.insert(t("t"), table(to.clone(), "bigint"));
    let id = uid(UidKind::Column, "t.id");
    let ids = Plan::ids(&["t"], &[("t", "id")]);
    Plan {
        logical: vec![
            p(Change::Column(ColumnChange::AlterColumnNumbering {
                uid: id.clone(),
                column: t("t").column("id"),
                ty: "bigint".parse().unwrap(),
                from,
                to,
            })),
            p(Change::Column(ColumnChange::AlterColumnType {
                uid: id,
                column: t("t").column("id"),
                from: int(),
                to: "bigint".parse().unwrap(),
                from_nullable: false,
                to_nullable: false,
                from_collation: None,
                to_collation: None,
                through_external_partitions: false,
                using: None,
            })),
        ],
        before,
        after,
        before_ids: ids.clone(),
        after_ids: ids,
    }
}

#[test]
fn a_numbering_source_given_up_goes_before_the_retype_and_one_put_on_goes_after() {
    use pbps_model::{Identity, ValueSource};
    let identity = ValueSource::Identity(Identity::new(1, 1));
    let none = ModuleDeps::new();
    // Given up for a default the new type takes (DEC-1889.1, rank -3 before -1).
    let plan = numbered_and_retyped(identity.clone(), ValueSource::Default("0".into()));
    let (ops, fx, baseline) = plan.analysed(ModuleEdits::InPlace);
    assert_eq!(
        run(&ops, &fx, &baseline, &[0, 1], &none, Checks::ALL),
        [],
        "the numbering first is accepted"
    );
    // An identity turned into an owned sequence goes first too (rank -3).
    let serial = ValueSource::Sequence(pbps_model::OwnedSequence::serial());
    let plan = numbered_and_retyped(identity.clone(), serial);
    let (ops, fx, baseline) = plan.analysed(ModuleEdits::InPlace);
    assert_eq!(
        run(&ops, &fx, &baseline, &[0, 1], &none, Checks::ALL),
        [],
        "an identity turned into a sequence goes before the retype"
    );
    // Negative: put on a column the plan retypes, the sequence is created
    // `AS` the final type, so the numbering first is refused and the retype
    // first accepted.
    let plan = numbered_and_retyped(ValueSource::None, identity);
    let (ops, fx, baseline) = plan.analysed(ModuleEdits::InPlace);
    assert!(
        !run(&ops, &fx, &baseline, &[0, 1], &none, Checks::ALL).is_empty(),
        "a source put on before the retype is refused"
    );
    assert_eq!(run(&ops, &fx, &baseline, &[1, 0], &none, Checks::ALL), []);
}

#[test]
fn a_key_the_baseline_lacks_is_ended_after_the_step_that_makes_it() {
    // Three steps over a key the baseline does not hold: 0 makes it, 1 ends it,
    // 2 makes it again, as a default dropped and set around a module change.
    let (ops, fx, baseline) = attached_partition().analysed(ModuleEdits::InPlace);
    let key = fx
        .iter()
        .flat_map(|e| e.creates.iter().chain(&e.removes))
        .find_map(|r| match r {
            Resource::Object(key, _) | Resource::Column(key) => {
                (baseline.holds(key) == Some(false)).then(|| key.clone())
            }
        })
        .expect("a key the plan makes and the baseline lacks");
    let make = Effects {
        creates: vec![Resource::Object(key.clone(), Incarnation::Final)],
        ..Effects::default()
    };
    let end = Effects {
        removes: vec![Resource::Object(key.clone(), Incarnation::Base)],
        ..Effects::default()
    };
    let fx = [make.clone(), end, make];
    let none = ModuleDeps::new();
    // The second making is a later incarnation, so it follows the ending.
    assert_eq!(
        run(&ops, &fx, &baseline, &[0, 1, 2], &none, Checks::ALL),
        []
    );
    // Negative: the ending cannot come before the making it ends.
    let reversed = run(&ops, &fx, &baseline, &[1, 0, 2], &none, Checks::ALL);
    assert!(
        reversed.iter().any(|v| matches!(v, Violation::Edge { .. })),
        "{reversed:?}"
    );
    // Negative: with the baseline guard off the key counts as held by it, and
    // the ending must precede the making.
    let held = Checks {
        baseline: false,
        ..Checks::ALL
    };
    assert!(!run(&ops, &fx, &baseline, &[0, 1, 2], &none, held).is_empty());
}

/// `par.v` has its default changed from `1` to `2`, and the standing
/// partition `pt` is set to the parent's text (op 1) and to a default of its
/// own (op 2): ops 0 (parent), 1 (take back), 2 (own).
fn parent_default_changes_under_a_partition() -> Plan {
    use pbps_model::{PartitionBound, PartitionColumn, PartitionOf, ValueSource};
    let parent = |default: &str| {
        let mut table = table_with(&[]);
        let mut column = Column::new(int());
        column.value_source = ValueSource::Default(default.into());
        table.columns.insert("v".into(), column);
        table
    };
    let member = |own: Option<&str>| {
        let mut table = table_with(&[]);
        table.partition_of = Some(PartitionOf {
            parent: t("par"),
            bound: PartitionBound::Default,
            columns: own
                .map(|d| {
                    (
                        "v".into(),
                        PartitionColumn {
                            default: Some(d.into()),
                            not_null: false,
                        },
                    )
                })
                .into_iter()
                .collect(),
        });
        table
    };
    let (mut before, mut after) = (Schema::default(), Schema::default());
    before.tables.insert(t("par"), parent("1"));
    before.tables.insert(t("pt"), member(None));
    after.tables.insert(t("par"), parent("2"));
    after.tables.insert(t("pt"), member(Some("9")));
    let ids = Plan::ids(&["par", "pt"], &[("par", "v")]);
    let pt = uid(UidKind::Table, "pt");
    let set = |to: Option<&str>| {
        p(Change::Partition(PartitionChange::SetPartitionDefault {
            uid: pt.clone(),
            table: t("pt"),
            parent: t("par"),
            column: "v".into(),
            from: None,
            to: to.map(Into::into),
            fallback: Some("2".into()),
        }))
    };
    Plan {
        logical: vec![
            p(Change::Column(ColumnChange::AlterColumnDefault {
                uid: uid(UidKind::Column, "par.v"),
                column: t("par").column("v"),
                from: Some("1".into()),
                to: Some("2".into()),
            })),
            set(None),
            set(Some("9")),
        ],
        before,
        after,
        before_ids: ids.clone(),
        after_ids: ids,
    }
}

#[test]
fn a_partition_taking_back_its_parents_default_does_not_wait_for_the_parents_change() {
    let (ops, fx, baseline) =
        parent_default_changes_under_a_partition().analysed(ModuleEdits::InPlace);
    let none = ModuleDeps::new();
    // The take-back writes the parent's own text, which the parent's
    // recursion writes again whichever runs first (DEC-1954.9).
    for order in [[0, 1, 2], [1, 0, 2]] {
        assert_eq!(
            run(&ops, &fx, &baseline, &order, &none, Checks::ALL),
            [],
            "{order:?}"
        );
    }
    // Negative: a default of the partition's own is overwritten by the
    // parent's change, so it still follows it.
    let early = run(&ops, &fx, &baseline, &[2, 0, 1], &none, Checks::ALL);
    assert!(!early.is_empty(), "{early:?}");
}

#[test]
fn a_partition_created_beside_a_parent_column_add_runs_in_either_order() {
    use pbps_model::{PartitionBound, PartitionOf};
    let member = {
        let mut table = table_with(&[]);
        table.partition_of = Some(PartitionOf {
            parent: t("par"),
            bound: PartitionBound::Default,
            columns: Default::default(),
        });
        table
    };
    let mut after = Schema::default();
    after.tables.insert(t("par"), table_with(&["id", "extra"]));
    after.tables.insert(t("pt"), member.clone());
    let plan = Plan {
        logical: vec![
            p(Change::Table(TableChange::CreateTable {
                uid: uid(UidKind::Table, "par"),
                name: t("par"),
                table: Box::new(table_with(&["id"])),
                beside_default: None,
                moves_at_most: None,
            })),
            p(Change::Table(TableChange::CreateTable {
                uid: uid(UidKind::Table, "pt"),
                name: t("pt"),
                table: Box::new(member),
                beside_default: None,
                moves_at_most: None,
            })),
            p(Change::Column(ColumnChange::AddColumn {
                uid: uid(UidKind::Column, "par.extra"),
                table: t("par"),
                name: "extra".into(),
                column: Box::new(Column::new(int())),
            })),
        ],
        before: Schema::default(),
        after,
        before_ids: IdsFile::default(),
        after_ids: Plan::ids(&["par", "pt"], &[("par", "id"), ("par", "extra")]),
    };
    let (ops, fx, baseline) = plan.analysed(ModuleEdits::InPlace);
    let none = ModuleDeps::new();
    // The parent's column add recurses into a partition created before it, and
    // a partition created after copies the column (DEC-1954.9).
    for order in [[0, 1, 2], [0, 2, 1]] {
        assert_eq!(
            run(&ops, &fx, &baseline, &order, &none, Checks::ALL),
            [],
            "{order:?}"
        );
    }
    // Negative: the parent table itself must exist first.
    let early = run(&ops, &fx, &baseline, &[1, 0, 2], &none, Checks::ALL);
    assert!(!early.is_empty(), "{early:?}");
}

/// The effect graph over `order`, settled with either tie-break: the
/// positions in `order` that the settled plan takes, in turn.
fn settled(
    ops: &Operations,
    fx: &[Effects],
    baseline: &Baseline,
    order: &[usize],
    hoist: bool,
) -> Vec<usize> {
    let reordered = crate::order::reordered_operations(ops, order);
    let effects: Vec<Effects> = order.iter().map(|&i| fx[i].clone()).collect();
    let g = graph(
        reordered.as_slice(),
        &effects,
        baseline,
        &ModuleDeps::new(),
        Checks::ALL,
    );
    let mut schedule = super::schedule::Schedule::of_graph(&g, reordered.as_slice());
    if hoist {
        schedule = schedule.hoisting();
    }
    let changes = pbps_model::ChangeSet {
        changes: reordered.iter().map(|o| o.planned().clone()).collect(),
    };
    let settled = schedule.settle_raw(changes).unwrap();
    settled.sequence.iter().map(|&i| order[i]).collect()
}

/// #1956: two writes of one resource keep their base order whichever
/// tie-break settles them, from either order they arrive in.
#[test]
fn two_writes_to_one_resource_settle_in_their_base_order_under_either_tie_break() {
    let plan = two_rows_of_one_table();
    let (ops, fx, baseline) = plan.analysed(ModuleEdits::InPlace);
    for hoist in [false, true] {
        for order in [[0, 1], [1, 0]] {
            assert_eq!(
                settled(&ops, &fx, &baseline, &order, hoist),
                [0, 1],
                "{order:?} hoist={hoist}"
            );
        }
    }
}

/// #1956: whatever order a plan arrives in, settling its effect graph gives
/// an order the replay accepts, and settling that again changes nothing.
#[test]
fn every_settled_order_passes_the_replay_and_settles_to_itself() {
    let none = ModuleDeps::new();
    for plan in [
        create_then_add_column(),
        two_dropped_tables(),
        two_rows_of_one_table(),
    ] {
        let (ops, fx, baseline) = plan.analysed(ModuleEdits::InPlace);
        let n = ops.as_slice().len();
        let orders: Vec<Vec<usize>> = if n == 2 {
            vec![vec![0, 1], vec![1, 0]]
        } else {
            vec![(0..n).collect()]
        };
        for order in orders {
            for hoist in [false, true] {
                let out = settled(&ops, &fx, &baseline, &order, hoist);
                assert_eq!(
                    run(&ops, &fx, &baseline, &out, &none, Checks::ALL),
                    [],
                    "{order:?} -> {out:?}"
                );
                assert_eq!(settled(&ops, &fx, &baseline, &out, hoist), out);
            }
        }
        // Negative: the order the plan arrives in is refused where it is
        // not the settled one.
        if n == 2 {
            assert_ne!(run(&ops, &fx, &baseline, &[1, 0], &none, Checks::ALL), []);
        }
    }
}

/// DEC-1956.1: the reason of an effect edge is the effect's, not the
/// source's; a write-write pair is identity on an object and data on values
/// or rows; a search's proposal is a handover.
#[test]
fn each_edge_maps_to_one_sealed_reason_by_the_effect_behind_it() {
    use super::edges::{Edge, Source};
    use super::schedule::reason;
    use pbps_model::resolver::OrderReason;
    let plan = two_rows_of_one_table();
    let (ops, fx, baseline) = plan.analysed(ModuleEdits::InPlace);
    let g = graph(
        ops.as_slice(),
        &fx,
        &baseline,
        &ModuleDeps::new(),
        Checks::ALL,
    );
    let ww = g
        .edges
        .iter()
        .find(|e| matches!(e.because, Because::WriteWrite(_)))
        .expect("two rows of one table are two writes of it");
    assert_eq!(reason(ww, ops.as_slice()), OrderReason::Data);
    // The table's key, as the effects hold it: no caller can make one up.
    let table = fx[0]
        .requires
        .iter()
        .find_map(|r| {
            if let Requirement::Exists(key @ ObjectKey::Table(_)) = r {
                Some(key.clone())
            } else {
                None
            }
        })
        .expect("a row requires its table");
    let edge = |source, because| Edge {
        before: 0,
        after: 1,
        source,
        because,
    };
    let of = |source, because| reason(&edge(source, because), ops.as_slice());
    assert_eq!(
        of(
            Source::Effect,
            Because::WriteWrite(Resource::Object(table.clone(), Incarnation::Final))
        ),
        OrderReason::Identity
    );
    assert_eq!(
        of(
            Source::Effect,
            Because::WriteWrite(Resource::Column(table.clone()))
        ),
        OrderReason::Data
    );
    assert_eq!(
        of(Source::Effect, Because::Creates(table.clone())),
        OrderReason::Structural
    );
    assert_eq!(
        of(Source::Effect, Because::Replaces(table.clone())),
        OrderReason::Identity
    );
    // The source decides only where it is the whole story.
    assert_eq!(
        of(Source::Binding, Because::Creates(table.clone())),
        OrderReason::Binding
    );
    assert_eq!(
        of(Source::Search, Because::Creates(table.clone())),
        OrderReason::Identity
    );
    assert_eq!(
        of(Source::Declared, Because::Declared),
        OrderReason::Structural
    );
    // Negative: a catalog edge is read by its effect like any other.
    assert_eq!(
        of(Source::Catalog, Because::Writes(table)),
        OrderReason::Data
    );
}

// The effects #1998 found too narrow: each order below was verified clean
// although the engine refuses it, or it runs to a different result.

/// `t(id, n)` keyed by `id`, under the check `ck` the baseline and the
/// desired state give as here, with one row `1` updated as `update` says.
fn checked(was: &str, will: &str, update: pbps_model::Cell) -> Plan {
    let table = |check: &str| {
        let mut table = table_with(&["id", "n"]);
        table.primary_key = Some(pbps_model::PrimaryKey {
            name: None,
            columns: vec!["id".into()],
            storage_parameters: Default::default(),
            filegroup: None,
        });
        table.checks.insert(
            "ck".into(),
            pbps_model::CheckConstraint {
                expression: check.into(),
            },
        );
        table
    };
    let (mut before, mut after) = (Schema::default(), Schema::default());
    before.tables.insert(t("t"), table(was));
    after.tables.insert(t("t"), table(will));
    let ids = Plan::ids(&["t"], &[("t", "id"), ("t", "n")]);
    let mut logical = vec![p(Change::Row(RowChange::UpdateRow {
        table: t("t"),
        key_column: "id".into(),
        key: RowKey::from("1"),
        columns: [("n".into(), (pbps_model::Cell::Value(Value::Int(5)), update))]
            .into_iter()
            .collect(),
        unchanged: Default::default(),
        types: Default::default(),
        after_types: Default::default(),
        key_type: Default::default(),
    }))];
    if was != will {
        logical.insert(
            0,
            p(Change::Constraint(ConstraintChange::DropCheck {
                table: t("t"),
                name: "ck".into(),
            })),
        );
        logical.push(p(Change::Constraint(ConstraintChange::AddCheck {
            table: t("t"),
            name: "ck".into(),
            constraint: pbps_model::CheckConstraint {
                expression: will.into(),
            },
        })));
    }
    Plan {
        logical,
        before,
        after,
        before_ids: ids.clone(),
        after_ids: ids,
    }
}

/// #1998 item 1: a check replaced under its own name stands in the way of a
/// row the old one would refuse, as a dropped one does.
#[test]
fn a_row_update_waits_for_a_check_replaced_under_its_name_and_not_for_one_kept() {
    let none = ModuleDeps::new();
    let minus = pbps_model::Cell::Value(Value::Int(-1));
    let plan = checked("n > 0", "n < 0", minus.clone());
    let (ops, fx, baseline) = plan.analysed(ModuleEdits::InPlace);
    // Drop, update, add: the row is written while no check stands.
    assert_eq!(
        run(&ops, &fx, &baseline, &[0, 1, 2], &none, Checks::ALL),
        []
    );
    // Negative: the update before the old check's drop.
    let early = run(&ops, &fx, &baseline, &[1, 0, 2], &none, Checks::ALL);
    assert!(
        early.iter().any(|v| matches!(
            v,
            Violation::StillPresent {
                key: ObjectKey::Part {
                    part: pbps_model::operation::PartKey::Check(n),
                    ..
                },
                ..
            } if n.raw() == "ck"
        )),
        "{early:?}"
    );
    // A check the plan keeps is no obligation of the row's.
    let kept = checked("n > 0", "n > 0", pbps_model::Cell::Value(Value::Int(7)));
    let (_, fx, _) = kept.analysed(ModuleEdits::InPlace);
    assert!(
        !fx[0]
            .requires
            .iter()
            .any(|r| matches!(r, Requirement::Absent(_))),
        "{:?}",
        fx[0].requires
    );
}

/// #1998 item 1, the comparison the differ makes: a unique constraint over a
/// column the plan renames, or one whose storage parameters alone change,
/// is kept and not replaced, so a row written beside it waits for nothing.
#[test]
fn a_unique_constraint_kept_through_a_rename_or_a_parameter_change_is_not_replaced() {
    let unique = |column: &str, fill: Option<&str>| pbps_model::UniqueConstraint {
        columns: vec![column.into()],
        storage_parameters: fill
            .map(|f| [("fillfactor".to_owned(), f.to_owned())].into())
            .unwrap_or_default(),
        filegroup: None,
    };
    let requires_absent =
        |was: pbps_model::UniqueConstraint, will: pbps_model::UniqueConstraint, renamed: bool| {
            let table = |u: pbps_model::UniqueConstraint, n: &str| {
                let mut table = table_with(&["id", n]);
                table.unique.insert("u".into(), u);
                table
            };
            let now = if renamed { "m" } else { "n" };
            let (mut before, mut after) = (Schema::default(), Schema::default());
            before.tables.insert(t("t"), table(was, "n"));
            after.tables.insert(t("t"), table(will, now));
            let column = uid(UidKind::Column, "t.n");
            let ids = |name: &str| {
                let mut ids = Plan::ids(&["t"], &[("t", "id")]);
                ids.columns.insert(column.clone(), t("t").column(name));
                ids
            };
            let plan = Plan {
                logical: vec![row("t", "1")],
                before,
                after,
                before_ids: ids("n"),
                after_ids: ids(now),
            };
            let (_, fx, _) = plan.analysed(ModuleEdits::InPlace);
            fx[0].requires.iter().any(|r| {
                matches!(
                    r,
                    Requirement::Absent(ObjectKey::Part {
                        part: pbps_model::operation::PartKey::Unique(_),
                        ..
                    })
                )
            })
        };
    assert!(!requires_absent(unique("n", None), unique("m", None), true));
    assert!(!requires_absent(
        unique("n", Some("70")),
        unique("n", Some("90")),
        false
    ));
    // Negative: one moved to another column is replaced.
    assert!(requires_absent(
        unique("n", None),
        unique("id", None),
        false
    ));
}

/// #1998 item 2: `SET n = DEFAULT` writes the default the plan leaves, so it
/// follows the step that installs it.
#[test]
fn a_row_updated_to_its_default_follows_the_default_it_takes() {
    use pbps_model::ValueSource;
    let mut plan = checked("n > 0", "n > 0", pbps_model::Cell::Default("3".into()));
    plan.after
        .tables
        .get_mut(&t("t"))
        .unwrap()
        .columns
        .get_mut("n")
        .unwrap()
        .value_source = ValueSource::Default("3".into());
    plan.logical.insert(
        0,
        p(Change::Column(ColumnChange::AlterColumnDefault {
            uid: uid(UidKind::Column, "t.n"),
            column: t("t").column("n"),
            from: None,
            to: Some("3".into()),
        })),
    );
    let (ops, fx, baseline) = plan.analysed(ModuleEdits::InPlace);
    let none = ModuleDeps::new();
    assert_eq!(run(&ops, &fx, &baseline, &[0, 1], &none, Checks::ALL), []);
    // Negative: the update before the default is set.
    assert!(!run(&ops, &fx, &baseline, &[1, 0], &none, Checks::ALL).is_empty());
}

/// #1998 items 3 and 9: a new foreign key validates the child's values
/// against the parent's rows, so it follows a parent row the plan inserts.
#[test]
fn a_foreign_key_added_follows_the_parent_rows_the_plan_writes() {
    let parent = {
        let mut table = table_with(&["id"]);
        table.primary_key = Some(pbps_model::PrimaryKey {
            name: None,
            columns: vec!["id".into()],
            storage_parameters: Default::default(),
            filegroup: None,
        });
        table
    };
    let key = ForeignKey {
        columns: vec!["pid".into()],
        references_table: t("p"),
        references_columns: vec!["id".into()],
        on_delete: ReferentialAction::default(),
        on_update: ReferentialAction::default(),
    };
    let mut child = table_with(&["pid"]);
    let mut before = Schema::default();
    before.tables.insert(t("p"), parent.clone());
    before.tables.insert(t("c"), child.clone());
    child.foreign_keys.insert("fk".into(), key.clone());
    let mut after = Schema::default();
    after.tables.insert(t("p"), parent);
    after.tables.insert(t("c"), child);
    let ids = Plan::ids(&["p", "c"], &[("p", "id"), ("c", "pid")]);
    let plan = Plan {
        logical: vec![
            p(Change::Row(RowChange::InsertRow {
                table: t("p"),
                key_column: "id".into(),
                identity_key: false,
                key: RowKey::from("1"),
                row: [("id".into(), Value::Int(1))].into_iter().collect::<Row>(),
                defaults: Default::default(),
                types: Default::default(),
            })),
            p(Change::Constraint(ConstraintChange::AddForeignKey {
                table: t("c"),
                name: "fk".into(),
                constraint: Box::new(key),
            })),
        ],
        before,
        after,
        before_ids: ids.clone(),
        after_ids: ids,
    };
    let (ops, fx, baseline) = plan.analysed(ModuleEdits::InPlace);
    let none = ModuleDeps::new();
    assert_eq!(run(&ops, &fx, &baseline, &[0, 1], &none, Checks::ALL), []);
    // Negative: the key before the parent row it would check against.
    assert!(!run(&ops, &fx, &baseline, &[1, 0], &none, Checks::ALL).is_empty());
}

/// #1998 item 6: a key the baseline lacks, made and then ended by the plan,
/// is gone after the ending: a step that needs the plan's instance cannot
/// follow it.
#[test]
fn a_key_the_plan_makes_and_ends_is_not_found_after_its_ending() {
    let (ops, fx, baseline) = attached_partition().analysed(ModuleEdits::InPlace);
    let key = fx
        .iter()
        .flat_map(|e| e.creates.iter().chain(&e.removes))
        .find_map(|r| match r {
            Resource::Object(key, _) | Resource::Column(key) => {
                (baseline.holds(key) == Some(false)).then(|| key.clone())
            }
        })
        .expect("a key the plan makes and the baseline lacks");
    let make = Effects {
        creates: vec![Resource::Object(key.clone(), Incarnation::Final)],
        ..Effects::default()
    };
    let end = Effects {
        removes: vec![Resource::Object(key.clone(), Incarnation::Base)],
        ..Effects::default()
    };
    let need = Effects {
        requires: vec![Requirement::Is(key.clone(), Incarnation::Final)],
        ..Effects::default()
    };
    let none = ModuleDeps::new();
    let replay = |order: [usize; 3]| {
        let fx = [make.clone(), end.clone(), need.clone()];
        let at: Vec<usize> = order.to_vec();
        let reordered = crate::order::reordered_operations(&ops, &at);
        let effects: Vec<Effects> = at.iter().map(|&i| fx[i].clone()).collect();
        super::verify::verify_with(
            reordered.as_slice(),
            &effects,
            &baseline,
            &none,
            Checks::ALL,
        )
    };
    // Made, needed, ended.
    assert!(
        !replay([0, 2, 1])
            .iter()
            .any(|v| matches!(v, Violation::Unmet { .. })),
        "{:?}",
        replay([0, 2, 1])
    );
    // Negative: needed after its ending.
    assert!(
        replay([0, 1, 2]).iter().any(|v| matches!(
            v,
            Violation::Unmet {
                requirement: Requirement::Is(k, Incarnation::Final),
                ..
            } if *k == key
        )),
        "{:?}",
        replay([0, 1, 2])
    );
}

/// #1998 item 7: a default dropped from a column the plan renames reads the
/// column under the name it spells, so it stays on its side of the rename.
#[test]
fn a_default_dropped_by_the_old_name_runs_before_the_rename() {
    let mut plan = renamed_default(None);
    plan.logical = vec![
        p(Change::Column(ColumnChange::AlterColumnDefault {
            uid: uid(UidKind::Column, "t.a"),
            column: t("t").column("a"),
            from: Some("1".into()),
            to: None,
        })),
        p(Change::Column(ColumnChange::RenameColumn {
            uid: uid(UidKind::Column, "t.a"),
            table: t("t"),
            from: "a".into(),
            to: "b".into(),
            table_was: None,
        })),
    ];
    let (ops, fx, baseline) = plan.analysed(ModuleEdits::InPlace);
    let none = ModuleDeps::new();
    assert_eq!(run(&ops, &fx, &baseline, &[0, 1], &none, Checks::ALL), []);
    // Negative: renamed first, the drop would spell a name that is gone.
    assert!(!run(&ops, &fx, &baseline, &[1, 0], &none, Checks::ALL).is_empty());
}

/// #1998 item 10: a default turned into an identity is removed by a change
/// of its own, and the numbering, whose `from` the differ gives as `None`,
/// still goes after it.
#[test]
fn a_numbering_put_on_a_column_with_a_default_follows_the_default_s_removal() {
    use pbps_model::{Identity, ValueSource};
    let table = |source: ValueSource| {
        let mut table = table_with(&[]);
        let mut n = Column::new(int());
        n.nullable = false;
        n.value_source = source;
        table.columns.insert("n".into(), n);
        table
    };
    let identity = ValueSource::Identity(Identity::new(1, 1));
    let (mut before, mut after) = (Schema::default(), Schema::default());
    before
        .tables
        .insert(t("t"), table(ValueSource::Default("0".into())));
    after.tables.insert(t("t"), table(identity.clone()));
    let ids = Plan::ids(&["t"], &[("t", "n")]);
    let plan = Plan {
        logical: vec![
            p(Change::Column(ColumnChange::AlterColumnDefault {
                uid: uid(UidKind::Column, "t.n"),
                column: t("t").column("n"),
                from: Some("0".into()),
                to: None,
            })),
            p(Change::Column(ColumnChange::AlterColumnNumbering {
                uid: uid(UidKind::Column, "t.n"),
                column: t("t").column("n"),
                ty: int(),
                from: ValueSource::None,
                to: identity,
            })),
        ],
        before,
        after,
        before_ids: ids.clone(),
        after_ids: ids,
    };
    let (ops, fx, baseline) = plan.analysed(ModuleEdits::InPlace);
    let none = ModuleDeps::new();
    assert_eq!(run(&ops, &fx, &baseline, &[0, 1], &none, Checks::ALL), []);
    // Negative: the identity put on while the default stands.
    assert!(!run(&ops, &fx, &baseline, &[1, 0], &none, Checks::ALL).is_empty());
}

/// #1998 item 4's limit: a column the plan creates NOT NULL is NOT NULL
/// from its creation, which produces no NOT NULL fact, so a replica identity
/// switched to an index over it requires none (#2111 review).
#[test]
fn a_replica_identity_switched_to_an_index_over_a_new_not_null_column_verifies_clean() {
    use pbps_model::{Index, IndexColumn, IndexKey, IndexMethod, ReplicaIdentity};
    let index = Index {
        columns: vec![IndexColumn {
            key: IndexKey::Column("a".into()),
            descending: false,
            opclass: None,
            collation: None,
            opclass_parameters: Default::default(),
        }],
        include: vec![],
        unique: true,
        filter: None,
        method: IndexMethod::Btree,
        storage_parameters: Default::default(),
        filegroup: None,
    };
    let mut a = Column::new(int());
    a.nullable = false;
    let mut will = table_with(&["id"]);
    will.columns.insert("a".into(), a.clone());
    will.indexes.insert("ix".into(), index.clone());
    will.replica_identity = Some(ReplicaIdentity::Index("ix".into()));
    let (mut before, mut after) = (Schema::default(), Schema::default());
    before.tables.insert(t("t"), table_with(&["id"]));
    after.tables.insert(t("t"), will);
    let plan = Plan {
        logical: vec![
            p(Change::Column(ColumnChange::AddColumn {
                uid: uid(UidKind::Column, "t.a"),
                table: t("t"),
                name: "a".into(),
                column: Box::new(a),
            })),
            p(Change::Index(IndexChange::AddIndex {
                table: t("t"),
                name: "ix".into(),
                index: Box::new(index),
                clustered: false,
                rehearsal: None,
            })),
            p(Change::TableProperty(
                TablePropertyChange::SetReplicaIdentity {
                    uid: uid(UidKind::Table, "t"),
                    table: t("t"),
                    to: Some(ReplicaIdentity::Index("ix".into())),
                },
            )),
        ],
        before,
        after,
        before_ids: Plan::ids(&["t"], &[("t", "id")]),
        after_ids: Plan::ids(&["t"], &[("t", "id"), ("t", "a")]),
    };
    let (ops, fx, baseline) = plan.analysed(ModuleEdits::InPlace);
    let none = ModuleDeps::new();
    assert_eq!(
        run(&ops, &fx, &baseline, &[0, 1, 2], &none, Checks::ALL),
        []
    );
    // Negative: the switch before the index it selects.
    assert!(!run(&ops, &fx, &baseline, &[0, 2, 1], &none, Checks::ALL).is_empty());
}

/// `t(a)` with a default, and a plan that takes the default off and then
/// either renames the column or retypes it. Ops 0 (the removal) and 1.
fn default_taken_off(then_rename: bool) -> Plan {
    use pbps_model::ValueSource;
    let with_default = |name: &str, default: Option<&str>, ty: &str| {
        let mut table = table_with(&["id"]);
        let mut column = Column::new(ty.parse().unwrap());
        if let Some(text) = default {
            column.value_source = ValueSource::Default(text.into());
        }
        table.columns.insert(name.into(), column);
        table
    };
    let (mut before, mut after) = (Schema::default(), Schema::default());
    before
        .tables
        .insert(t("t"), with_default("a", Some("1"), "int"));
    let moved = uid(UidKind::Column, "t.a");
    let named = |column: &str| {
        let mut ids = Plan::ids(&["t"], &[("t", "id")]);
        ids.columns.insert(moved.clone(), t("t").column(column));
        ids
    };
    let removal = p(Change::Column(ColumnChange::AlterColumnDefault {
        uid: moved.clone(),
        column: t("t").column("a"),
        from: Some("1".into()),
        to: None,
    }));
    let (second, later, ids) = if then_rename {
        after.tables.insert(t("t"), with_default("b", None, "int"));
        (
            p(Change::Column(ColumnChange::RenameColumn {
                uid: moved.clone(),
                table: t("t"),
                from: "a".into(),
                to: "b".into(),
                table_was: None,
            })),
            "b",
            named("b"),
        )
    } else {
        after
            .tables
            .insert(t("t"), with_default("a", None, "bigint"));
        (
            p(Change::Column(ColumnChange::AlterColumnType {
                uid: moved.clone(),
                column: t("t").column("a"),
                from: "int".parse().unwrap(),
                to: "bigint".parse().unwrap(),
                from_nullable: true,
                to_nullable: true,
                from_collation: None,
                to_collation: None,
                through_external_partitions: false,
                using: None,
            })),
            "a",
            named("a"),
        )
    };
    let _ = later;
    Plan {
        logical: vec![removal, second],
        before,
        after,
        before_ids: named("a"),
        after_ids: ids,
    }
}

/// A removal that spells the column by its old name goes before the rename
/// that moves the name; a retype of the same column is no such move, and the
/// default goes before it by `Absent` alone (DEC-1168.1, DEC-1968.2).
#[test]
fn a_base_spelled_reader_precedes_the_rename_of_what_it_names_and_not_a_retype() {
    let none = ModuleDeps::new();
    let rewrite_edges = |plan: &Plan| -> Vec<(usize, usize)> {
        let (ops, fx, baseline) = plan.analysed(ModuleEdits::InPlace);
        graph(ops.as_slice(), &fx, &baseline, &none, Checks::ALL)
            .edges
            .iter()
            .filter(|e| matches!(e.because, Because::Rewrites(_)))
            .map(|e| (e.before, e.after))
            .collect()
    };
    let renamed = default_taken_off(true);
    assert_eq!(rewrite_edges(&renamed), [(0, 1)]);
    // The order that runs the rename first is refused by that edge.
    let (ops, fx, baseline) = renamed.analysed(ModuleEdits::InPlace);
    let violations = run(&ops, &fx, &baseline, &[1, 0], &none, Checks::ALL);
    assert!(
        violations.iter().any(|v| matches!(
            v,
            Violation::Edge { edge, .. } if matches!(edge.because, Because::Rewrites(_))
        )),
        "{violations:?}"
    );
    // Negative: a retype of the same column draws no rewrite edge, either
    // way, so the removal is ordered by the default alone.
    let retyped = default_taken_off(false);
    assert_eq!(rewrite_edges(&retyped), []);
    let (ops, fx, baseline) = retyped.analysed(ModuleEdits::InPlace);
    assert_eq!(run(&ops, &fx, &baseline, &[0, 1], &none, Checks::ALL), []);
}

/// The default of `t.a` taken off under the name the rename gave the column,
/// `b`: the removal is the plan's second step, so it spells the name the
/// column has once the rename has run (DEC-1968.2, review of #2120).
fn default_taken_off_after_the_rename() -> Plan {
    use pbps_model::ValueSource;
    let table = |name: &str, default: Option<&str>| {
        let mut table = table_with(&["id"]);
        let mut column = Column::new(int());
        if let Some(text) = default {
            column.value_source = ValueSource::Default(text.into());
        }
        table.columns.insert(name.into(), column);
        table
    };
    let (mut before, mut after) = (Schema::default(), Schema::default());
    before.tables.insert(t("t"), table("a", Some("1")));
    after.tables.insert(t("t"), table("b", None));
    let moved = uid(UidKind::Column, "t.a");
    let named = |column: &str| {
        let mut ids = Plan::ids(&["t"], &[("t", "id")]);
        ids.columns.insert(moved.clone(), t("t").column(column));
        ids
    };
    Plan {
        logical: vec![
            p(Change::Column(ColumnChange::RenameColumn {
                uid: moved.clone(),
                table: t("t"),
                from: "a".into(),
                to: "b".into(),
                table_was: None,
            })),
            p(Change::Column(ColumnChange::AlterColumnDefault {
                uid: moved.clone(),
                column: t("t").column("b"),
                from: Some("1".into()),
                to: None,
            })),
        ],
        before,
        after,
        before_ids: named("a"),
        after_ids: named("b"),
    }
}

#[test]
fn a_final_spelled_reader_of_the_base_follows_the_rename_it_names_the_column_by() {
    let none = ModuleDeps::new();
    let plan = default_taken_off_after_the_rename();
    let (ops, fx, baseline) = plan.analysed(ModuleEdits::InPlace);
    let rewrites: Vec<(usize, usize)> = graph(ops.as_slice(), &fx, &baseline, &none, Checks::ALL)
        .edges
        .iter()
        .filter(|e| matches!(e.because, Because::Rewrites(_)))
        .map(|e| (e.before, e.after))
        .collect();
    assert_eq!(rewrites, [(0, 1)]);
    // The removal first would name a column that has no such name yet.
    assert_eq!(run(&ops, &fx, &baseline, &[0, 1], &none, Checks::ALL), []);
    let violations = run(&ops, &fx, &baseline, &[1, 0], &none, Checks::ALL);
    assert!(
        violations.iter().any(|v| matches!(
            v,
            Violation::Edge { edge, .. } if matches!(edge.because, Because::Rewrites(_))
        )),
        "{violations:?}"
    );
}

/// A column renamed and retyped in one plan: the retype names the column by
/// its new name, and the foreign key into it is the baseline's, spelled by
/// the old one (review of #2120).
#[test]
fn a_retype_of_a_renamed_column_still_waits_for_the_foreign_key_into_it() {
    use pbps_model::ValueSource;
    let _ = ValueSource::None;
    let mut before = Schema::default();
    before.tables.insert(t("p"), table_with(&["id"]));
    let mut child = table_with(&["pid"]);
    child.foreign_keys.insert(
        "fk".into(),
        ForeignKey {
            columns: vec!["pid".into()],
            references_table: t("p"),
            references_columns: vec!["id".into()],
            on_delete: ReferentialAction::NoAction,
            on_update: ReferentialAction::NoAction,
        },
    );
    before.tables.insert(t("c"), child.clone());
    let mut after = Schema::default();
    after.tables.insert(t("p"), table_with(&["key"]));
    child.foreign_keys.clear();
    after.tables.insert(t("c"), child);
    let moved = uid(UidKind::Column, "p.id");
    let mut before_ids = Plan::ids(&["p", "c"], &[("c", "pid")]);
    before_ids
        .columns
        .insert(moved.clone(), t("p").column("id"));
    let mut after_ids = Plan::ids(&["p", "c"], &[("c", "pid")]);
    after_ids
        .columns
        .insert(moved.clone(), t("p").column("key"));
    let plan = Plan {
        logical: vec![
            p(Change::Column(ColumnChange::RenameColumn {
                uid: moved.clone(),
                table: t("p"),
                from: "id".into(),
                to: "key".into(),
                table_was: None,
            })),
            p(Change::Column(ColumnChange::AlterColumnType {
                uid: moved,
                column: t("p").column("key"),
                from: int(),
                to: "bigint".parse().unwrap(),
                from_nullable: true,
                to_nullable: true,
                from_collation: None,
                to_collation: None,
                through_external_partitions: false,
                using: None,
            })),
            p(Change::Constraint(ConstraintChange::DropForeignKey {
                table: t("c"),
                name: "fk".into(),
            })),
        ],
        before,
        after,
        before_ids,
        after_ids,
    };
    let (ops, fx, _) = plan.analysed(ModuleEdits::InPlace);
    let waits = |x: &Effects| {
        x.requires
            .iter()
            .any(|r| matches!(r, Requirement::Absent(ObjectKey::Part { .. })))
    };
    assert!(waits(&fx[1]), "{:?}", fx[1].requires);
    // Negative: a retype of a column no foreign key names waits for none.
    assert!(!waits(&fx[0]), "{:?}", fx[0].requires);
    let _ = ops;
}

/// `t(id, a, n)`, with `a` renamed to `b` by the plan, and one row updated:
/// `n` changes, and `b` is held to its recorded value when `guard` says so
/// (review of #2120).
fn update_beside_a_rename(guard: bool) -> Plan {
    let (mut before, mut after) = (Schema::default(), Schema::default());
    before.tables.insert(t("t"), table_with(&["id", "a", "n"]));
    after.tables.insert(t("t"), table_with(&["id", "b", "n"]));
    let moved = uid(UidKind::Column, "t.a");
    let named = |column: &str| {
        let mut ids = Plan::ids(&["t"], &[("t", "id"), ("t", "n")]);
        ids.columns.insert(moved.clone(), t("t").column(column));
        ids
    };
    let unchanged = if guard {
        [("b".into(), pbps_model::Cell::Value(Value::Int(7)))]
            .into_iter()
            .collect()
    } else {
        Default::default()
    };
    Plan {
        logical: vec![
            p(Change::Column(ColumnChange::RenameColumn {
                uid: moved.clone(),
                table: t("t"),
                from: "a".into(),
                to: "b".into(),
                table_was: None,
            })),
            p(Change::Row(RowChange::UpdateRow {
                table: t("t"),
                key_column: "id".into(),
                key: RowKey::from("1"),
                columns: [(
                    "n".into(),
                    (
                        pbps_model::Cell::Value(Value::Int(5)),
                        pbps_model::Cell::Value(Value::Int(6)),
                    ),
                )]
                .into_iter()
                .collect(),
                unchanged,
                types: Default::default(),
                after_types: Default::default(),
                key_type: Default::default(),
            })),
        ],
        before,
        after,
        before_ids: named("a"),
        after_ids: named("b"),
    }
}

/// The update's guards read the columns it leaves alone and its key, so a
/// rename of one of them goes first (review of #2120).
#[test]
fn a_row_update_waits_for_the_rename_of_a_column_its_guards_read() {
    let none = ModuleDeps::new();
    let guarded = update_beside_a_rename(true);
    let (ops, fx, baseline) = guarded.analysed(ModuleEdits::InPlace);
    assert_eq!(run(&ops, &fx, &baseline, &[0, 1], &none, Checks::ALL), []);
    let early = run(&ops, &fx, &baseline, &[1, 0], &none, Checks::ALL);
    assert!(
        early.iter().any(|v| matches!(
            v,
            Violation::Edge { edge, .. } if matches!(edge.because, Because::Rewrites(_))
        )),
        "{early:?}"
    );
    // Negative: an update that holds that column to nothing is free of the
    // rename.
    let free = update_beside_a_rename(false);
    let (ops, fx, baseline) = free.analysed(ModuleEdits::InPlace);
    assert_eq!(run(&ops, &fx, &baseline, &[1, 0], &none, Checks::ALL), []);
}

/// `t(id, a)` gains a nullable column `c` with no default, and one row is
/// inserted spelling `a` alone; `held` says whether the insert's `types`
/// carry `c`, which its postcondition then holds to NULL (#2079).
fn insert_beside_a_new_column(held: bool) -> Plan {
    let (mut before, mut after) = (Schema::default(), Schema::default());
    before.tables.insert(t("t"), table_with(&["id", "a"]));
    after.tables.insert(t("t"), table_with(&["id", "a", "c"]));
    let mut types: std::collections::BTreeMap<pbps_model::ColumnName, ColumnType> =
        [("a".into(), int())].into_iter().collect();
    if held {
        types.insert("c".into(), int());
    }
    Plan {
        logical: vec![
            p(Change::Column(ColumnChange::AddColumn {
                uid: uid(UidKind::Column, "t.c"),
                table: t("t"),
                name: "c".into(),
                column: Box::new(Column::new(int())),
            })),
            p(Change::Row(RowChange::InsertRow {
                table: t("t"),
                key_column: "id".into(),
                identity_key: false,
                key: RowKey::from("3"),
                row: [("a".into(), Value::Int(5))].into_iter().collect::<Row>(),
                defaults: Default::default(),
                types,
            })),
        ],
        before,
        after,
        before_ids: Plan::ids(&["t"], &[("t", "id"), ("t", "a")]),
        after_ids: Plan::ids(&["t"], &[("t", "id"), ("t", "a"), ("t", "c")]),
    }
}

/// An insert's postcondition reads every column in its `types`, the ones it
/// leaves at NULL among them, so an insert ahead of the `AddColumn` of such
/// a column is refused: the engine refuses it, `column "c" does not exist`
/// (#2079).
#[test]
fn a_row_insert_waits_for_a_new_column_its_postcondition_reads() {
    let none = ModuleDeps::new();
    let held = insert_beside_a_new_column(true);
    let (ops, fx, baseline) = held.analysed(ModuleEdits::InPlace);
    assert_eq!(run(&ops, &fx, &baseline, &[0, 1], &none, Checks::ALL), []);
    let early = run(&ops, &fx, &baseline, &[1, 0], &none, Checks::ALL);
    assert!(
        early.iter().any(|v| matches!(
            v,
            Violation::Edge { edge, .. } if matches!(edge.because, Because::Creates(_))
        )),
        "{early:?}"
    );
    // Negative: an insert whose statement never names the column is free of
    // it.
    let free = insert_beside_a_new_column(false);
    let (ops, fx, baseline) = free.analysed(ModuleEdits::InPlace);
    assert_eq!(run(&ops, &fx, &baseline, &[1, 0], &none, Checks::ALL), []);
}

/// `c` and `d` added to `t`, and, when `apart`, `d` to `u` instead (#2080).
fn two_added_columns(apart: bool) -> Plan {
    let other = if apart { "u" } else { "t" };
    let (mut before, mut after) = (Schema::default(), Schema::default());
    for name in ["t", "u"] {
        before.tables.insert(t(name), table_with(&["id"]));
    }
    after.tables.insert(t("t"), table_with(&["id", "c"]));
    after.tables.insert(t("u"), table_with(&["id"]));
    after
        .tables
        .get_mut(&t(other))
        .unwrap()
        .columns
        .insert("d".into(), Column::new(int()));
    let add = |table: &str, name: &str| {
        p(Change::Column(ColumnChange::AddColumn {
            uid: uid(UidKind::Column, &format!("{table}.{name}")),
            table: t(table),
            name: name.into(),
            column: Box::new(Column::new(int())),
        }))
    };
    let base = [("t", "id"), ("u", "id")];
    Plan {
        logical: vec![add("t", "c"), add(other, "d")],
        before,
        after,
        before_ids: Plan::ids(&["t", "u"], &base),
        after_ids: Plan::ids(
            &["t", "u"],
            &[&base[..], &[("t", "c"), (other, "d")]].concat(),
        ),
    }
}

/// Two columns added to one table are two writes of its column order, which
/// the engine appends to, so the plan's order between them is kept: swapped,
/// the table ends with `d, c` (#2080). Added to two tables, they are free.
#[test]
fn two_columns_added_to_one_table_keep_the_plans_order() {
    let none = ModuleDeps::new();
    let together = two_added_columns(false);
    let (ops, fx, baseline) = together.analysed(ModuleEdits::InPlace);
    assert_eq!(run(&ops, &fx, &baseline, &[0, 1], &none, Checks::ALL), []);
    let swapped = run(&ops, &fx, &baseline, &[1, 0], &none, Checks::ALL);
    assert!(
        swapped.iter().any(|v| matches!(
            v,
            Violation::Edge { edge, .. } if matches!(
                &edge.because,
                Because::WriteWrite(Resource::Object(ObjectKey::ColumnOrder(_), _))
            )
        )),
        "{swapped:?}"
    );
    // Negative: one column on each of two tables.
    let apart = two_added_columns(true);
    let (ops, fx, baseline) = apart.analysed(ModuleEdits::InPlace);
    assert_eq!(run(&ops, &fx, &baseline, &[1, 0], &none, Checks::ALL), []);
}

/// `t(id, a)` with `a` dropped, and a row inserted that writes `id` alone;
/// `a` is NOT NULL with no default when `required`, otherwise nullable
/// (#2086).
fn insert_beside_a_dropped_column(required: bool) -> Plan {
    let mut was = table_with(&["id", "a"]);
    was.columns.get_mut("a").unwrap().nullable = !required;
    let (mut before, mut after) = (Schema::default(), Schema::default());
    before.tables.insert(t("t"), was);
    after.tables.insert(t("t"), table_with(&["id"]));
    Plan {
        logical: vec![
            p(Change::Column(ColumnChange::DropColumn {
                uid: uid(UidKind::Column, "t.a"),
                column: t("t").column("a"),
            })),
            p(Change::Row(RowChange::InsertRow {
                table: t("t"),
                key_column: "id".into(),
                identity_key: false,
                key: RowKey::from("3"),
                row: Row::default(),
                defaults: Default::default(),
                types: Default::default(),
            })),
        ],
        before,
        after,
        before_ids: Plan::ids(&["t"], &[("t", "id"), ("t", "a")]),
        after_ids: Plan::ids(&["t"], &[("t", "id")]),
    }
}

/// The final stage states a reversed effect leg in the refusal's own words:
/// both steps by position and subject, and no key's internal rendering
/// (#2993).
#[test]
fn the_final_stage_states_a_backward_effect_leg_in_plain_words() {
    use super::finish::{self, FinishError, Inputs};
    let finish = |reversed: bool| {
        let mut plan = insert_beside_a_dropped_column(true);
        if reversed {
            plan.logical.reverse();
        }
        let changes = pbps_model::ChangeSet {
            changes: plan.logical.clone(),
        };
        finish::check(
            &super::propose(changes),
            Inputs {
                before: crate::Side {
                    schema: &plan.before,
                    ids: &plan.before_ids,
                },
                after: crate::Side {
                    schema: &plan.after,
                    ids: &plan.after_ids,
                },
                modules: &ModuleDeps::new(),
            },
            &pbps_dialect::MinimalDialect,
            super::shadow::Stage::Offline,
            finish::Catalog {
                slots: None,
                membership: None,
                opening: None,
            },
            &[],
            false,
            &mut Default::default(),
        )
        .map(|repair| assert!(repair.is_none()))
    };
    finish(false).unwrap();
    let error = finish(true).expect_err("the insert runs while the column still refuses it");
    assert!(matches!(error, FinishError::Backward { .. }), "{error}");
    let message = error.to_string();
    assert!(
        message.contains("step 1.0 (app.t) before step 0.0 (app.t)")
            && message.contains("the first removes what the second needs gone"),
        "{message}"
    );
    assert!(
        !message.contains("Uid") && !message.contains("Recorded"),
        "{message}"
    );
}

#[test]
fn offline_finish_repairs_the_backward_row_effect_leg() {
    use super::finish::{self, Inputs};
    let fixture = insert_beside_a_dropped_column(true);
    let changes = pbps_model::ChangeSet {
        changes: fixture.logical.iter().rev().cloned().collect(),
    };
    let done = finish::offline(
        super::plan::state(super::propose(changes)),
        Inputs {
            before: crate::Side {
                schema: &fixture.before,
                ids: &fixture.before_ids,
            },
            after: crate::Side {
                schema: &fixture.after,
                ids: &fixture.after_ids,
            },
            modules: &ModuleDeps::new(),
        },
        &pbps_dialect::MinimalDialect,
    )
    .unwrap();
    assert_eq!(done.changes().changes, fixture.logical);
}

/// While a NOT NULL column with no default stands, the engine refuses a row
/// inserted without it, so the insert waits for the column's drop. A
/// nullable column lets the row in, in either order (#2086).
#[test]
fn a_row_insert_waits_for_the_drop_of_a_not_null_column_it_leaves_out() {
    let none = ModuleDeps::new();
    let required = insert_beside_a_dropped_column(true);
    let (ops, fx, baseline) = required.analysed(ModuleEdits::InPlace);
    assert_eq!(run(&ops, &fx, &baseline, &[0, 1], &none, Checks::ALL), []);
    let early = run(&ops, &fx, &baseline, &[1, 0], &none, Checks::ALL);
    assert!(
        early.iter().any(|v| matches!(
            v,
            Violation::Edge { edge, .. } if matches!(
                &edge.because,
                Because::Frees(ObjectKey::NotNull(_))
            )
        )),
        "{early:?}"
    );
    // Negative: a nullable column lets the row in while it stands.
    let free = insert_beside_a_dropped_column(false);
    let (ops, fx, baseline) = free.analysed(ModuleEdits::InPlace);
    assert_eq!(run(&ops, &fx, &baseline, &[1, 0], &none, Checks::ALL), []);
    // Negative: a NOT NULL column the plan keeps and gives an identity is
    // filled by the engine once the identity is on, so the insert does not
    // wait for its NOT NULL to go (#2175 review).
    let mut numbered = insert_beside_a_dropped_column(true);
    numbered.logical.remove(0);
    let mut kept = table_with(&["id", "a"]);
    let a = kept.columns.get_mut("a").unwrap();
    a.nullable = false;
    a.value_source = pbps_model::ValueSource::Identity(pbps_model::Identity::new(1, 1));
    numbered.after.tables.insert(t("t"), kept);
    numbered.after_ids = numbered.before_ids.clone();
    let (_, fx, _) = numbered.analysed(ModuleEdits::InPlace);
    assert!(
        !fx[0]
            .requires
            .iter()
            .any(|r| matches!(r, Requirement::Absent(ObjectKey::NotNull(_)))),
        "{:?}",
        fx[0].requires
    );
    // Negative: a table with a trigger the plan keeps, which may fill the
    // column before the row is checked: the engine says whether it does
    // (#2175 review).
    let trigger = (
        ModuleId::Trigger {
            on: t("t"),
            name: "fill".into(),
        },
        Module {
            kind: ModuleKind::Trigger,
            definition: "BEFORE INSERT ON t FOR EACH ROW EXECUTE FUNCTION f()".into(),
            description: None,
            options: Default::default(),
        },
    );
    let mut triggered = insert_beside_a_dropped_column(true);
    for side in [&mut triggered.before, &mut triggered.after] {
        side.modules.insert(trigger.0.clone(), trigger.1.clone());
    }
    let (ops, fx, baseline) = triggered.analysed(ModuleEdits::InPlace);
    assert_eq!(run(&ops, &fx, &baseline, &[1, 0], &none, Checks::ALL), []);
    // So does one whose text or description the plan changes: it is changed
    // in one step and stands throughout (#2175 review).
    let mut rewritten = insert_beside_a_dropped_column(true);
    rewritten
        .before
        .modules
        .insert(trigger.0.clone(), trigger.1.clone());
    let mut new_text = trigger.1.clone();
    new_text.definition = "BEFORE INSERT  ON t FOR EACH ROW EXECUTE FUNCTION g()".into();
    new_text.description = Some("fills a".into());
    rewritten.after.modules.insert(trigger.0.clone(), new_text);
    let (ops, fx, baseline) = rewritten.analysed(ModuleEdits::InPlace);
    assert_eq!(run(&ops, &fx, &baseline, &[1, 0], &none, Checks::ALL), []);
    // But a trigger the plan drops may be gone when the row is written, so
    // the insert still waits (#2175 review).
    let mut dropped = insert_beside_a_dropped_column(true);
    dropped.before.modules.insert(trigger.0, trigger.1);
    let (ops, fx, baseline) = dropped.analysed(ModuleEdits::InPlace);
    assert_ne!(run(&ops, &fx, &baseline, &[1, 0], &none, Checks::ALL), []);
}

/// A parent `p` and a child `c` whose foreign key stands throughout, over the
/// columns given, and the two rows the plan inserts, the child's first.
fn rows_across(
    parent_columns: &[&str],
    key: &[&str],
    child_columns: &[&str],
    parent_row: &[(&str, i64)],
    child_row: &[(&str, i64)],
) -> Plan {
    let strings = |v: &[&str]| {
        v.iter()
            .map(|c| pbps_model::ColumnName::from(*c))
            .collect::<Vec<_>>()
    };
    let mut parent = table_with(parent_columns);
    parent.unique.insert(
        "u".into(),
        pbps_model::UniqueConstraint {
            columns: strings(key),
            storage_parameters: Default::default(),
            filegroup: None,
        },
    );
    let mut child = table_with(&[&["id"], child_columns].concat());
    child.foreign_keys.insert(
        "fk".into(),
        ForeignKey {
            columns: strings(child_columns),
            references_table: t("p"),
            references_columns: strings(key),
            on_delete: ReferentialAction::default(),
            on_update: ReferentialAction::default(),
        },
    );
    let (mut before, mut after) = (Schema::default(), Schema::default());
    for schema in [&mut before, &mut after] {
        schema.tables.insert(t("p"), parent.clone());
        schema.tables.insert(t("c"), child.clone());
    }
    let mut columns: Vec<(&str, &str)> = parent_columns.iter().map(|c| ("p", *c)).collect();
    columns.extend(child_columns.iter().map(|c| ("c", *c)));
    columns.push(("c", "id"));
    let ids = Plan::ids(&["p", "c"], &columns);
    let insert = |table: &str, key_column: &str, cells: &[(&str, i64)]| {
        p(Change::Row(RowChange::InsertRow {
            table: t(table),
            key_column: key_column.into(),
            identity_key: false,
            key: RowKey::from(cells[0].1.to_string().as_str()),
            row: cells
                .iter()
                .map(|(c, v)| ((*c).into(), Value::Int(*v)))
                .collect::<Row>(),
            defaults: Default::default(),
            types: Default::default(),
        }))
    };
    Plan {
        logical: vec![
            insert("c", "id", child_row),
            insert("p", parent_columns[0], parent_row),
        ],
        before,
        after,
        before_ids: ids.clone(),
        after_ids: ids,
    }
}

/// A child row waits for the parent's rows whatever its reference names, a
/// unique column other than the key or several columns: the order is table
/// against table and reads no value (DEC-1968.2).
#[test]
fn a_child_row_waits_for_the_parent_rows_whatever_its_reference_names() {
    let none = ModuleDeps::new();
    for plan in [
        // A unique column that is not the parent's key.
        rows_across(
            &["id", "code"],
            &["code"],
            &["pcode"],
            &[("id", 1), ("code", 9)],
            &[("id", 1), ("pcode", 9)],
        ),
        // Two columns.
        rows_across(
            &["a", "b"],
            &["a", "b"],
            &["pa", "pb"],
            &[("a", 1), ("b", 2)],
            &[("id", 1), ("pa", 1), ("pb", 2)],
        ),
        // A value no parent row holds: the table is the dependency.
        rows_across(
            &["id", "code"],
            &["code"],
            &["pcode"],
            &[("id", 1), ("code", 9)],
            &[("id", 1), ("pcode", 8)],
        ),
    ] {
        let (ops, fx, baseline) = plan.analysed(ModuleEdits::InPlace);
        // The child first, as the differ's row order may leave it.
        let early = run(&ops, &fx, &baseline, &[0, 1], &none, Checks::ALL);
        assert!(
            early.iter().any(|v| matches!(v, Violation::Edge { .. })),
            "{early:?}"
        );
        assert_eq!(run(&ops, &fx, &baseline, &[1, 0], &none, Checks::ALL), []);
    }
}

/// A retype of a column a foreign key stands over, through the differ, whose
/// result the test build's observer judges: a key the plan keeps is recorded
/// as a dependent that stands, never failed (DEC-1954.6; review of #2120).
#[test]
fn a_retype_beside_a_foreign_key_the_plan_keeps_is_recorded_and_not_refused() {
    let mut parent = table_with(&["id"]);
    parent.primary_key = Some(pbps_model::PrimaryKey {
        name: None,
        columns: vec!["id".into()],
        storage_parameters: Default::default(),
        filegroup: None,
    });
    let mut child = table_with(&["pid"]);
    child.foreign_keys.insert(
        "fk".into(),
        ForeignKey {
            columns: vec!["pid".into()],
            references_table: t("p"),
            references_columns: vec!["id".into()],
            on_delete: ReferentialAction::NoAction,
            on_update: ReferentialAction::NoAction,
        },
    );
    let mut before = Schema::default();
    before.tables.insert(t("p"), parent.clone());
    before.tables.insert(t("c"), child.clone());
    let mut after = Schema::default();
    parent
        .columns
        .insert("id".into(), Column::new("bigint".parse().unwrap()));
    child
        .columns
        .insert("pid".into(), Column::new("bigint".parse().unwrap()));
    after.tables.insert(t("p"), parent);
    after.tables.insert(t("c"), child);
    let ids = Plan::ids(&["p", "c"], &[("p", "id"), ("c", "pid")]);
    let plan = crate::diff(
        crate::Side {
            schema: &before,
            ids: &ids,
        },
        crate::Side {
            schema: &after,
            ids: &ids,
        },
        &pbps_dialect::MinimalDialect,
        &pbps_model::Hints::default(),
    )
    .unwrap();
    assert!(
        plan.changes.iter().any(|p| matches!(
            p.change,
            Change::Column(ColumnChange::AlterColumnType { .. })
        )),
        "{plan:?}"
    );
    assert!(
        !plan.changes.iter().any(|p| matches!(
            p.change,
            Change::Constraint(ConstraintChange::DropForeignKey { .. })
        )),
        "{plan:?}"
    );
}

fn plain_row(table: &str, key: i64, cells: &[(&str, i64)]) -> PlannedChange {
    p(Change::Row(RowChange::InsertRow {
        table: t(table),
        key_column: "id".into(),
        identity_key: false,
        key: RowKey::from(key.to_string().as_str()),
        // A real payload leaves the key column to `key`.
        row: cells
            .iter()
            .map(|(c, v)| ((*c).into(), Value::Int(*v)))
            .collect::<Row>(),
        defaults: Default::default(),
        types: Default::default(),
    }))
}

fn reference(columns: &[&str], references: &[&str]) -> ForeignKey {
    ForeignKey {
        columns: columns.iter().map(|c| (*c).into()).collect(),
        references_table: t("p"),
        references_columns: references.iter().map(|c| (*c).into()).collect(),
        on_delete: ReferentialAction::default(),
        on_update: ReferentialAction::default(),
    }
}

/// `p` and `c`, the columns and unique keys given, `c` holding the foreign key
/// `fk`, both standing in both states, and the ids of every column named.
fn parent_and_child(
    parent_columns: &[&str],
    unique: &[&str],
    child_columns: &[&str],
    fk: ForeignKey,
    logical: Vec<PlannedChange>,
) -> Plan {
    let mut parent = table_with(parent_columns);
    parent.primary_key = Some(pbps_model::PrimaryKey {
        name: None,
        columns: vec!["id".into()],
        storage_parameters: Default::default(),
        filegroup: None,
    });
    if !unique.is_empty() {
        parent.unique.insert(
            "u".into(),
            pbps_model::UniqueConstraint {
                columns: unique.iter().map(|c| (*c).into()).collect(),
                storage_parameters: Default::default(),
                filegroup: None,
            },
        );
    }
    let mut child = table_with(child_columns);
    child.primary_key = Some(pbps_model::PrimaryKey {
        name: None,
        columns: vec!["id".into()],
        storage_parameters: Default::default(),
        filegroup: None,
    });
    child.foreign_keys.insert("fk".into(), fk);
    let (mut before, mut after) = (Schema::default(), Schema::default());
    for schema in [&mut before, &mut after] {
        schema.tables.insert(t("p"), parent.clone());
        schema.tables.insert(t("c"), child.clone());
    }
    let mut columns: Vec<(&str, &str)> = parent_columns.iter().map(|c| ("p", *c)).collect();
    columns.extend(child_columns.iter().map(|c| ("c", *c)));
    let ids = Plan::ids(&["p", "c"], &columns);
    Plan {
        logical,
        before,
        after,
        before_ids: ids.clone(),
        after_ids: ids,
    }
}

/// Rows keyed by `id` carry no `id` cell, so a reference over the key column
/// itself is read from the key (review of #2120).
#[test]
fn a_child_row_sharing_its_parents_primary_key_waits_for_the_parent_row() {
    let none = ModuleDeps::new();
    let plan = parent_and_child(
        &["id"],
        &[],
        &["id"],
        reference(&["id"], &["id"]),
        vec![plain_row("c", 1, &[]), plain_row("p", 1, &[])],
    );
    let (ops, fx, baseline) = plan.analysed(ModuleEdits::InPlace);
    assert!(
        run(&ops, &fx, &baseline, &[0, 1], &none, Checks::ALL)
            .iter()
            .any(|v| matches!(v, Violation::Edge { .. }))
    );
    assert_eq!(run(&ops, &fx, &baseline, &[1, 0], &none, Checks::ALL), []);
}

/// An update that sets one component of a composite reference resolves the
/// tuple it ends with, the cell it leaves alone included (review of #2120).
#[test]
fn a_child_update_of_one_component_of_a_composite_reference_waits_for_the_new_tuple() {
    let none = ModuleDeps::new();
    let update = p(Change::Row(RowChange::UpdateRow {
        table: t("c"),
        key_column: "id".into(),
        key: RowKey::from("1"),
        columns: [(
            "pa".into(),
            (
                pbps_model::Cell::Value(Value::Int(1)),
                pbps_model::Cell::Value(Value::Int(3)),
            ),
        )]
        .into_iter()
        .collect(),
        unchanged: [("pb".into(), pbps_model::Cell::Value(Value::Int(2)))]
            .into_iter()
            .collect(),
        types: Default::default(),
        after_types: Default::default(),
        key_type: Default::default(),
    }));
    let plan = parent_and_child(
        &["id", "a", "b"],
        &["a", "b"],
        &["id", "pa", "pb"],
        reference(&["pa", "pb"], &["a", "b"]),
        vec![update, plain_row("p", 1, &[("a", 3), ("b", 2)])],
    );
    let (ops, fx, baseline) = plan.analysed(ModuleEdits::InPlace);
    assert!(
        run(&ops, &fx, &baseline, &[0, 1], &none, Checks::ALL)
            .iter()
            .any(|v| matches!(v, Violation::Edge { .. }))
    );
    assert_eq!(run(&ops, &fx, &baseline, &[1, 0], &none, Checks::ALL), []);
}

fn delete(table: &str, key: i64, cells: &[(&str, i64)]) -> PlannedChange {
    p(Change::Row(RowChange::DeleteRow {
        table: t(table),
        key_column: "id".into(),
        key: RowKey::from(key.to_string().as_str()),
        cause: pbps_model::change::DeleteCause::Undeclared,
        row: cells
            .iter()
            .map(|(c, v)| ((*c).into(), pbps_model::Cell::Value(Value::Int(*v))))
            .collect(),
        dropped: Default::default(),
        types: Default::default(),
        after_types: Default::default(),
        key_type: None,
    }))
}

/// The row that held the referenced values goes after the rows that name
/// them, as the row keyed by them does (review of #2120).
#[test]
fn a_parent_row_deleted_with_the_child_that_names_its_unique_value_goes_last() {
    let none = ModuleDeps::new();
    let plan = parent_and_child(
        &["id", "code"],
        &["code"],
        &["id", "pcode"],
        reference(&["pcode"], &["code"]),
        vec![
            delete("p", 1, &[("code", 9)]),
            delete("c", 1, &[("pcode", 9)]),
        ],
    );
    let (ops, fx, baseline) = plan.analysed(ModuleEdits::InPlace);
    assert!(
        run(&ops, &fx, &baseline, &[0, 1], &none, Checks::ALL)
            .iter()
            .any(|v| matches!(v, Violation::Edge { .. }))
    );
    assert_eq!(run(&ops, &fx, &baseline, &[1, 0], &none, Checks::ALL), []);
}

/// Two rows swap the values of a unique index the plan rebuilds around them
/// (its INCLUDE list changes): the index is absent while they move, so no
/// name changes hands and the effects find no cycle (review of #2120).
#[test]
fn rows_swapping_the_values_of_a_rebuilt_unique_index_draw_no_cycle() {
    use pbps_model::{Index, IndexColumn, IndexKey, IndexMethod};
    let index = |include: &[&str]| Index {
        columns: vec![IndexColumn {
            key: IndexKey::Column("code".into()),
            descending: false,
            opclass: None,
            collation: None,
            opclass_parameters: Default::default(),
        }],
        include: include.iter().map(|c| (*c).into()).collect(),
        unique: true,
        filter: None,
        method: IndexMethod::Btree,
        storage_parameters: Default::default(),
        filegroup: None,
    };
    let swap = |key: i64, from: i64, to: i64| {
        p(Change::Row(RowChange::UpdateRow {
            table: t("t"),
            key_column: "id".into(),
            key: RowKey::from(key.to_string().as_str()),
            columns: [(
                "code".into(),
                (
                    pbps_model::Cell::Value(Value::Int(from)),
                    pbps_model::Cell::Value(Value::Int(to)),
                ),
            )]
            .into_iter()
            .collect(),
            unchanged: Default::default(),
            types: Default::default(),
            after_types: Default::default(),
            key_type: Default::default(),
        }))
    };
    let table = |include: &[&str]| {
        let mut table = table_with(&["id", "code", "x"]);
        table.indexes.insert("ix".into(), index(include));
        table
    };
    let (mut before, mut after) = (Schema::default(), Schema::default());
    before.tables.insert(t("t"), table(&[]));
    after.tables.insert(t("t"), table(&["x"]));
    let ids = Plan::ids(&["t"], &[("t", "id"), ("t", "code"), ("t", "x")]);
    let plan = Plan {
        logical: vec![
            p(Change::Index(IndexChange::DropIndex {
                table: t("t"),
                name: "ix".into(),
            })),
            swap(1, 1, 2),
            swap(2, 2, 1),
            p(Change::Index(IndexChange::AddIndex {
                table: t("t"),
                name: "ix".into(),
                index: Box::new(index(&["x"])),
                clustered: false,
                rehearsal: None,
            })),
        ],
        before,
        after,
        before_ids: ids.clone(),
        after_ids: ids,
    };
    let (ops, fx, baseline) = plan.analysed(ModuleEdits::InPlace);
    let g = graph(
        ops.as_slice(),
        &fx,
        &baseline,
        &ModuleDeps::new(),
        Checks::ALL,
    );
    assert!(!g.has_cycle(ops.len()), "{:?}", g.edges);
}

/// A retained foreign key whose parent table the plan renames still stands,
/// so a child row waits for the parent row (review of #2120).
#[test]
fn a_foreign_key_into_a_renamed_table_still_orders_the_rows() {
    let none = ModuleDeps::new();
    let moved = uid(UidKind::Table, "p");
    let mut plan = parent_and_child(
        &["id"],
        &[],
        &["id", "pid"],
        reference(&["pid"], &["id"]),
        Vec::new(),
    );
    // After the plan the parent is `q`, and the child's key names it.
    let mut parent = plan.after.tables.remove(&t("p")).unwrap();
    parent.foreign_keys.clear();
    plan.after.tables.insert(t("q"), parent);
    plan.after
        .tables
        .get_mut(&t("c"))
        .unwrap()
        .foreign_keys
        .get_mut("fk")
        .unwrap()
        .references_table = t("q");
    plan.after_ids.tables.insert(moved.clone(), t("q"));
    plan.after_ids
        .columns
        .insert(uid(UidKind::Column, "p.id"), t("q").column("id"));
    let row = |table: &str, key: i64, cells: &[(&str, i64)]| {
        let mut row = plain_row(table, key, cells);
        if let Change::Row(RowChange::InsertRow { table: name, .. }) = &mut row.change {
            *name = t(table);
        }
        row
    };
    plan.logical = vec![
        p(Change::Table(TableChange::RenameTable {
            uid: moved,
            from: t("p"),
            to: t("q"),
            defaults: Vec::new(),
        })),
        row("c", 1, &[("pid", 1)]),
        row("q", 1, &[]),
    ];
    let (ops, fx, baseline) = plan.analysed(ModuleEdits::InPlace);
    let early = run(&ops, &fx, &baseline, &[0, 1, 2], &none, Checks::ALL);
    assert!(
        early.iter().any(|v| matches!(v, Violation::Edge { .. })),
        "{early:?}"
    );
    assert_eq!(
        run(&ops, &fx, &baseline, &[0, 2, 1], &none, Checks::ALL),
        []
    );
}

/// A child that omits its foreign-key column takes the column's literal
/// default, which names its parent row (review of #2120).
#[test]
fn a_child_row_taking_a_literal_default_for_its_reference_waits_for_the_parent() {
    let none = ModuleDeps::new();
    let child = p(Change::Row(RowChange::InsertRow {
        table: t("c"),
        key_column: "id".into(),
        identity_key: false,
        key: RowKey::from("1"),
        row: Row::default(),
        defaults: [("pid".into(), "1".to_owned())].into_iter().collect(),
        types: Default::default(),
    }));
    let mut plan = parent_and_child(
        &["id"],
        &[],
        &["id", "pid"],
        reference(&["pid"], &["id"]),
        vec![child, plain_row("p", 1, &[])],
    );
    for schema in [&mut plan.before, &mut plan.after] {
        schema
            .tables
            .get_mut(&t("c"))
            .unwrap()
            .columns
            .get_mut("pid")
            .unwrap()
            .value_source = pbps_model::ValueSource::Default("1".into());
    }
    let (ops, fx, baseline) = plan.analysed(ModuleEdits::InPlace);
    assert!(
        run(&ops, &fx, &baseline, &[0, 1], &none, Checks::ALL)
            .iter()
            .any(|v| matches!(v, Violation::Edge { .. }))
    );
    assert_eq!(run(&ops, &fx, &baseline, &[1, 0], &none, Checks::ALL), []);
}

/// The payloads of a delete spell a renamed column by the name the plan ends
/// with, so the parent's unique value is found under it (review of #2120).
#[test]
fn a_parent_row_deleted_under_a_renamed_unique_column_still_goes_after_its_child() {
    let none = ModuleDeps::new();
    let moved = uid(UidKind::Column, "p.code");
    let mut plan = parent_and_child(
        &["id", "code"],
        &["code"],
        &["id", "pcode"],
        reference(&["pcode"], &["code"]),
        vec![
            p(Change::Column(ColumnChange::RenameColumn {
                uid: moved.clone(),
                table: t("p"),
                from: "code".into(),
                to: "slug".into(),
                table_was: None,
            })),
            delete("p", 1, &[("slug", 9)]),
            delete("c", 1, &[("pcode", 9)]),
        ],
    );
    let parent = plan.after.tables.get_mut(&t("p")).unwrap();
    let column = parent.columns.shift_remove("code").unwrap();
    parent.columns.insert("slug".into(), column);
    parent.unique.get_mut("u").unwrap().columns = vec!["slug".into()];
    plan.after
        .tables
        .get_mut(&t("c"))
        .unwrap()
        .foreign_keys
        .get_mut("fk")
        .unwrap()
        .references_columns = vec!["slug".into()];
    plan.after_ids.columns.insert(moved, t("p").column("slug"));
    let (ops, fx, baseline) = plan.analysed(ModuleEdits::InPlace);
    assert!(
        run(&ops, &fx, &baseline, &[0, 1, 2], &none, Checks::ALL)
            .iter()
            .any(|v| matches!(v, Violation::Edge { .. }))
    );
    assert_eq!(
        run(&ops, &fx, &baseline, &[0, 2, 1], &none, Checks::ALL),
        []
    );
}

/// A unique key over a column the plan retypes may be rebuilt around the
/// retype, and rows that swap its values in the meantime draw no cycle
/// (review of #2120).
#[test]
fn rows_swapping_the_values_of_a_key_over_a_retyped_column_draw_no_cycle() {
    let swap = |key: i64, from: i64, to: i64| {
        p(Change::Row(RowChange::UpdateRow {
            table: t("t"),
            key_column: "id".into(),
            key: RowKey::from(key.to_string().as_str()),
            columns: [(
                "code".into(),
                (
                    pbps_model::Cell::Value(Value::Int(from)),
                    pbps_model::Cell::Value(Value::Int(to)),
                ),
            )]
            .into_iter()
            .collect(),
            unchanged: Default::default(),
            types: Default::default(),
            after_types: Default::default(),
            key_type: Default::default(),
        }))
    };
    let table = |ty: &str| {
        let mut table = table_with(&["id"]);
        table
            .columns
            .insert("code".into(), Column::new(ty.parse().unwrap()));
        table.unique.insert(
            "u".into(),
            pbps_model::UniqueConstraint {
                columns: vec!["code".into()],
                storage_parameters: Default::default(),
                filegroup: None,
            },
        );
        table
    };
    let (mut before, mut after) = (Schema::default(), Schema::default());
    before.tables.insert(t("t"), table("int"));
    after.tables.insert(t("t"), table("bigint"));
    let ids = Plan::ids(&["t"], &[("t", "id"), ("t", "code")]);
    let plan = Plan {
        logical: vec![
            p(Change::Column(ColumnChange::AlterColumnType {
                uid: uid(UidKind::Column, "t.code"),
                column: t("t").column("code"),
                from: "int".parse().unwrap(),
                to: "bigint".parse().unwrap(),
                from_nullable: true,
                to_nullable: true,
                from_collation: None,
                to_collation: None,
                through_external_partitions: false,
                using: None,
            })),
            swap(1, 1, 2),
            swap(2, 2, 1),
        ],
        before,
        after,
        before_ids: ids.clone(),
        after_ids: ids,
    };
    let (ops, fx, baseline) = plan.analysed(ModuleEdits::InPlace);
    let g = graph(
        ops.as_slice(),
        &fx,
        &baseline,
        &ModuleDeps::new(),
        Checks::ALL,
    );
    assert!(!g.has_cycle(ops.len()), "{:?}", g.edges);
}

/// A child waits for a parent's update, whatever value `SET c = DEFAULT` sets
/// (review of #2120).
#[test]
fn a_child_row_waits_for_a_parent_update_to_a_literal_default() {
    let none = ModuleDeps::new();
    let update = p(Change::Row(RowChange::UpdateRow {
        table: t("p"),
        key_column: "id".into(),
        key: RowKey::from("1"),
        columns: [(
            "code".into(),
            (
                pbps_model::Cell::Value(Value::Int(9)),
                pbps_model::Cell::Default("5".into()),
            ),
        )]
        .into_iter()
        .collect(),
        unchanged: Default::default(),
        types: Default::default(),
        after_types: Default::default(),
        key_type: Default::default(),
    }));
    let mut plan = parent_and_child(
        &["id", "code"],
        &["code"],
        &["id", "pcode"],
        reference(&["pcode"], &["code"]),
        vec![plain_row("c", 1, &[("pcode", 5)]), update],
    );
    for schema in [&mut plan.before, &mut plan.after] {
        schema
            .tables
            .get_mut(&t("p"))
            .unwrap()
            .columns
            .get_mut("code")
            .unwrap()
            .value_source = pbps_model::ValueSource::Default("5".into());
    }
    let (ops, fx, baseline) = plan.analysed(ModuleEdits::InPlace);
    assert!(
        run(&ops, &fx, &baseline, &[0, 1], &none, Checks::ALL)
            .iter()
            .any(|v| matches!(v, Violation::Edge { .. }))
    );
    assert_eq!(run(&ops, &fx, &baseline, &[1, 0], &none, Checks::ALL), []);
}

/// A parent row deleted while it held a literal default as its unique value
/// still ends the name its child holds it by.
#[test]
fn a_parent_row_deleted_holding_a_default_goes_after_its_child() {
    let none = ModuleDeps::new();
    let parent = p(Change::Row(RowChange::DeleteRow {
        table: t("p"),
        key_column: "id".into(),
        key: RowKey::from("1"),
        cause: pbps_model::change::DeleteCause::Undeclared,
        row: [("code".into(), pbps_model::Cell::Default("5".into()))]
            .into_iter()
            .collect(),
        dropped: Default::default(),
        types: Default::default(),
        after_types: Default::default(),
        key_type: None,
    }));
    let plan = parent_and_child(
        &["id", "code"],
        &["code"],
        &["id", "pcode"],
        reference(&["pcode"], &["code"]),
        vec![parent, delete("c", 1, &[("pcode", 5)])],
    );
    let (ops, fx, baseline) = plan.analysed(ModuleEdits::InPlace);
    assert!(
        run(&ops, &fx, &baseline, &[0, 1], &none, Checks::ALL)
            .iter()
            .any(|v| matches!(v, Violation::Edge { .. }))
    );
    assert_eq!(run(&ops, &fx, &baseline, &[1, 0], &none, Checks::ALL), []);
}

/// A default that is no literal names no value before it runs, and the child
/// still waits: the dependency is the table's (DEC-1968.2).
#[test]
fn a_child_row_taking_a_computed_default_for_its_reference_waits_for_the_parent() {
    let none = ModuleDeps::new();
    let child = p(Change::Row(RowChange::InsertRow {
        table: t("c"),
        key_column: "id".into(),
        identity_key: false,
        key: RowKey::from("1"),
        row: Row::default(),
        defaults: [("pid".into(), "app.next_parent()".to_owned())]
            .into_iter()
            .collect(),
        types: Default::default(),
    }));
    let mut plan = parent_and_child(
        &["id"],
        &[],
        &["id", "pid"],
        reference(&["pid"], &["id"]),
        vec![child, plain_row("p", 1, &[])],
    );
    for schema in [&mut plan.before, &mut plan.after] {
        schema
            .tables
            .get_mut(&t("c"))
            .unwrap()
            .columns
            .get_mut("pid")
            .unwrap()
            .value_source = pbps_model::ValueSource::Default("app.next_parent()".into());
    }
    let (ops, fx, baseline) = plan.analysed(ModuleEdits::InPlace);
    assert!(
        run(&ops, &fx, &baseline, &[0, 1], &none, Checks::ALL)
            .iter()
            .any(|v| matches!(v, Violation::Edge { .. }))
    );
    assert_eq!(run(&ops, &fx, &baseline, &[1, 0], &none, Checks::ALL), []);
}

/// A third table no foreign key joins to either is ordered by neither
/// (DEC-1968.2).
#[test]
fn a_table_no_foreign_key_joins_to_the_others_gets_no_row_edge() {
    let mut plan = parent_and_child(
        &["id"],
        &[],
        &["id", "pid"],
        reference(&["pid"], &["id"]),
        vec![
            plain_row("c", 1, &[("pid", 1)]),
            plain_row("p", 1, &[]),
            plain_row("u", 1, &[]),
        ],
    );
    for (schema, ids) in [
        (&mut plan.before, &mut plan.before_ids),
        (&mut plan.after, &mut plan.after_ids),
    ] {
        schema.tables.insert(t("u"), table_with(&["id"]));
        ids.tables.insert(uid(UidKind::Table, "u"), t("u"));
        ids.columns
            .insert(uid(UidKind::Column, "u.id"), t("u").column("id"));
    }
    let (ops, fx, baseline) = plan.analysed(ModuleEdits::InPlace);
    let g = graph(
        ops.as_slice(),
        &fx,
        &baseline,
        &ModuleDeps::new(),
        Checks::ALL,
    );
    assert!(
        g.edges.iter().all(|e| e.before != 2 && e.after != 2),
        "{:?}",
        g.edges
    );
}

/// Two tables that reference each other draw no row edge between them: the
/// differ leaves such tables in name order and does not refuse them
/// (`data::supply_order`), so the rows keep the order given in either
/// direction and the graph has no cycle.
#[test]
fn the_rows_of_two_tables_referencing_each_other_keep_the_order_given() {
    let none = ModuleDeps::new();
    let mut plan = parent_and_child(
        &["id", "cid"],
        &[],
        &["id", "pid"],
        reference(&["pid"], &["id"]),
        vec![
            plain_row("p", 1, &[("cid", 1)]),
            plain_row("c", 1, &[("pid", 1)]),
        ],
    );
    // And the parent references the child back.
    for schema in [&mut plan.before, &mut plan.after] {
        schema.tables.get_mut(&t("p")).unwrap().foreign_keys.insert(
            "back".into(),
            ForeignKey {
                columns: vec!["cid".into()],
                references_table: t("c"),
                references_columns: vec!["id".into()],
                on_delete: ReferentialAction::default(),
                on_update: ReferentialAction::default(),
            },
        );
    }
    let (ops, fx, baseline) = plan.analysed(ModuleEdits::InPlace);
    let g = graph(
        ops.as_slice(),
        &fx,
        &baseline,
        &ModuleDeps::new(),
        Checks::ALL,
    );
    assert!(!g.has_cycle(ops.len()), "{:?}", g.edges);
    assert_eq!(run(&ops, &fx, &baseline, &[0, 1], &none, Checks::ALL), []);
    // Negative: a chain that is no cycle keeps its edge.
    let chain = parent_and_child(
        &["id"],
        &[],
        &["id", "pid"],
        reference(&["pid"], &["id"]),
        vec![plain_row("p", 1, &[]), plain_row("c", 1, &[("pid", 1)])],
    );
    let (ops, fx, baseline) = chain.analysed(ModuleEdits::InPlace);
    assert!(
        run(&ops, &fx, &baseline, &[1, 0], &none, Checks::ALL)
            .iter()
            .any(|v| matches!(v, Violation::Edge { .. }))
    );
}

/// A child update that gives its reference up goes before the parent's
/// delete, as the child's own delete does (review of #2120).
#[test]
fn a_child_update_releasing_its_reference_goes_before_the_parent_row_is_deleted() {
    let none = ModuleDeps::new();
    let update = p(Change::Row(RowChange::UpdateRow {
        table: t("c"),
        key_column: "id".into(),
        key: RowKey::from("1"),
        columns: [(
            "pid".into(),
            (
                pbps_model::Cell::Value(Value::Int(1)),
                pbps_model::Cell::Value(Value::Null),
            ),
        )]
        .into_iter()
        .collect(),
        unchanged: Default::default(),
        types: Default::default(),
        after_types: Default::default(),
        key_type: Default::default(),
    }));
    let plan = parent_and_child(
        &["id"],
        &[],
        &["id", "pid"],
        reference(&["pid"], &["id"]),
        vec![update, delete("p", 1, &[])],
    );
    let (ops, fx, baseline) = plan.analysed(ModuleEdits::InPlace);
    assert!(
        run(&ops, &fx, &baseline, &[1, 0], &none, Checks::ALL)
            .iter()
            .any(|v| matches!(v, Violation::Edge { .. }))
    );
    assert_eq!(run(&ops, &fx, &baseline, &[0, 1], &none, Checks::ALL), []);
}

/// A foreign key into a table that the plan drops goes before that table's
/// rows are deleted; one that stands is no such obligation (review of #2120).
#[test]
fn a_parent_row_is_deleted_after_the_incoming_foreign_key_the_plan_drops() {
    let none = ModuleDeps::new();
    let mut dropped = parent_and_child(
        &["id"],
        &[],
        &["id", "pid"],
        reference(&["pid"], &["id"]),
        vec![
            p(Change::Constraint(ConstraintChange::DropForeignKey {
                table: t("c"),
                name: "fk".into(),
            })),
            delete("p", 1, &[]),
        ],
    );
    dropped
        .after
        .tables
        .get_mut(&t("c"))
        .unwrap()
        .foreign_keys
        .clear();
    let (ops, fx, baseline) = dropped.analysed(ModuleEdits::InPlace);
    assert_eq!(run(&ops, &fx, &baseline, &[0, 1], &none, Checks::ALL), []);
    assert!(
        run(&ops, &fx, &baseline, &[1, 0], &none, Checks::ALL)
            .iter()
            .any(|v| matches!(v, Violation::Edge { .. }))
    );
    // Negative: a key that stands is not waited for.
    let stands = parent_and_child(
        &["id"],
        &[],
        &["id", "pid"],
        reference(&["pid"], &["id"]),
        vec![delete("p", 1, &[])],
    );
    let (ops, fx, baseline) = stands.analysed(ModuleEdits::InPlace);
    let g = graph(
        ops.as_slice(),
        &fx,
        &baseline,
        &ModuleDeps::new(),
        Checks::ALL,
    );
    assert!(g.edges.is_empty(), "{:?}", g.edges);
}

/// The rows of tables in one cycle of foreign keys keep the order given, when
/// the order matters and the keys do not say: an insert, then an update of
/// the other table to reference it (review of #2120).
#[test]
fn the_rows_of_tables_in_a_cycle_of_foreign_keys_keep_their_relative_order() {
    let none = ModuleDeps::new();
    let update = p(Change::Row(RowChange::UpdateRow {
        table: t("c"),
        key_column: "id".into(),
        key: RowKey::from("1"),
        columns: [(
            "pid".into(),
            (
                pbps_model::Cell::Value(Value::Null),
                pbps_model::Cell::Value(Value::Int(1)),
            ),
        )]
        .into_iter()
        .collect(),
        unchanged: Default::default(),
        types: Default::default(),
        after_types: Default::default(),
        key_type: Default::default(),
    }));
    let mut plan = parent_and_child(
        &["id", "cid"],
        &[],
        &["id", "pid"],
        reference(&["pid"], &["id"]),
        vec![plain_row("p", 1, &[("cid", 1)]), update],
    );
    for schema in [&mut plan.before, &mut plan.after] {
        schema.tables.get_mut(&t("p")).unwrap().foreign_keys.insert(
            "back".into(),
            ForeignKey {
                columns: vec!["cid".into()],
                references_table: t("c"),
                references_columns: vec!["id".into()],
                on_delete: ReferentialAction::default(),
                on_update: ReferentialAction::default(),
            },
        );
    }
    let (ops, fx, baseline) = plan.analysed(ModuleEdits::InPlace);
    let g = graph(
        ops.as_slice(),
        &fx,
        &baseline,
        &ModuleDeps::new(),
        Checks::ALL,
    );
    assert!(!g.has_cycle(ops.len()), "{:?}", g.edges);
    assert_eq!(run(&ops, &fx, &baseline, &[0, 1], &none, Checks::ALL), []);
    assert!(
        run(&ops, &fx, &baseline, &[1, 0], &none, Checks::ALL)
            .iter()
            .any(|v| matches!(v, Violation::Edge { .. }))
    );
}

/// A check the plan tears down and puts back unchanged (the resolver does,
/// when its binding changes) is gone before a row is written, and back after
/// (review of #2120).
#[test]
fn a_row_update_waits_for_the_teardown_of_a_check_that_is_put_back_unchanged() {
    let none = ModuleDeps::new();
    let mut plan = checked("n > 0", "n > 0", pbps_model::Cell::Value(Value::Int(6)));
    plan.logical
        .push(p(Change::Constraint(ConstraintChange::DropCheck {
            table: t("t"),
            name: "ck".into(),
        })));
    plan.logical
        .push(p(Change::Constraint(ConstraintChange::AddCheck {
            table: t("t"),
            name: "ck".into(),
            constraint: pbps_model::CheckConstraint {
                expression: "n > 0".into(),
            },
        })));
    let (ops, fx, baseline) = plan.analysed(ModuleEdits::InPlace);
    // The update first meets the old check.
    let early = run(&ops, &fx, &baseline, &[0, 1, 2], &none, Checks::ALL);
    assert!(
        early.iter().any(|v| matches!(v, Violation::Edge { .. })),
        "{early:?}"
    );
    // Drop, update, add: the row is written while no check stands.
    assert_eq!(
        run(&ops, &fx, &baseline, &[1, 0, 2], &none, Checks::ALL),
        []
    );
    // Negative: a plan that takes nothing away puts no obligation on a row.
    let kept = checked("n > 0", "n > 0", pbps_model::Cell::Value(Value::Int(7)));
    let (ops, fx, baseline) = kept.analysed(ModuleEdits::InPlace);
    assert_eq!(run(&ops, &fx, &baseline, &[0], &none, Checks::ALL), []);
    let _ = (&ops, &fx);
}

/// The effects the scheduler consumes (`analyse`) read a foreign key the plan
/// drops and adds again as the baseline's: a parent's delete still waits for
/// its drop (review of #2120).
#[test]
fn a_parent_row_is_deleted_after_a_foreign_key_the_plan_rebuilds() {
    let none = ModuleDeps::new();
    let plan = parent_and_child(
        &["id"],
        &[],
        &["id", "pid"],
        reference(&["pid"], &["id"]),
        vec![
            p(Change::Constraint(ConstraintChange::DropForeignKey {
                table: t("c"),
                name: "fk".into(),
            })),
            delete("p", 1, &[]),
            p(Change::Constraint(ConstraintChange::AddForeignKey {
                table: t("c"),
                name: "fk".into(),
                constraint: Box::new(reference(&["pid"], &["id"])),
            })),
        ],
    );
    let ops = Operations::of_plan(&plan.logical, ModuleEdits::InPlace);
    let names = PlanNames::of(&plan.logical, &plan.after_ids).unwrap();
    let owners = PlanOwners::new(names, &plan.before_ids, &plan.after_ids);
    let (before, after) = (
        Snapshot {
            schema: &plan.before,
            ids: &plan.before_ids,
        },
        Snapshot {
            schema: &plan.after,
            ids: &plan.after_ids,
        },
    );
    let baseline = Baseline::of(before, &owners).expect("read the test baseline");
    let shadowed =
        super::shadow::analyse(&ops, &owners, before, after, &pbps_dialect::MinimalDialect)
            .expect("read the analysis baseline");
    let fx = shadowed.effects().expect("read every step");
    assert_eq!(run(&ops, fx, &baseline, &[0, 1, 2], &none, Checks::ALL), []);
    assert!(
        run(&ops, fx, &baseline, &[1, 0, 2], &none, Checks::ALL)
            .iter()
            .any(|v| matches!(v, Violation::Edge { .. }))
    );
}

/// The statement finds the row it deletes by its key column, which the row's
/// payload leaves out, so a rename of that column goes first (review of #2120).
#[test]
fn a_row_delete_waits_for_the_rename_of_its_key_column() {
    let none = ModuleDeps::new();
    let (mut before, mut after) = (Schema::default(), Schema::default());
    before.tables.insert(t("t"), table_with(&["a", "n"]));
    after.tables.insert(t("t"), table_with(&["k", "n"]));
    let moved = uid(UidKind::Column, "t.a");
    let named = |column: &str| {
        let mut ids = Plan::ids(&["t"], &[("t", "n")]);
        ids.columns.insert(moved.clone(), t("t").column(column));
        ids
    };
    let plan = Plan {
        logical: vec![
            p(Change::Column(ColumnChange::RenameColumn {
                uid: moved.clone(),
                table: t("t"),
                from: "a".into(),
                to: "k".into(),
                table_was: None,
            })),
            p(Change::Row(RowChange::DeleteRow {
                table: t("t"),
                key_column: "k".into(),
                key: RowKey::from("1"),
                cause: pbps_model::change::DeleteCause::Undeclared,
                row: [("n".into(), pbps_model::Cell::Value(Value::Int(5)))]
                    .into_iter()
                    .collect(),
                dropped: Default::default(),
                types: Default::default(),
                after_types: Default::default(),
                key_type: None,
            })),
        ],
        before,
        after,
        before_ids: named("a"),
        after_ids: named("k"),
    };
    let (ops, fx, baseline) = plan.analysed(ModuleEdits::InPlace);
    assert_eq!(run(&ops, &fx, &baseline, &[0, 1], &none, Checks::ALL), []);
    assert!(
        run(&ops, &fx, &baseline, &[1, 0], &none, Checks::ALL)
            .iter()
            .any(|v| matches!(v, Violation::Edge { .. }))
    );
}

/// A partition's own default follows its parent's, also when the parent's
/// column is renamed in the plan: the parent is read under each side's own
/// name for the column (review of #2120).
#[test]
fn a_partitions_default_follows_its_parents_default_through_a_column_rename() {
    use pbps_model::{PartitionBound, PartitionColumn, PartitionOf, ValueSource};
    let with_default = |name: &str, default: &str| {
        let mut table = table_with(&["id"]);
        let mut column = Column::new(int());
        column.value_source = ValueSource::Default(default.into());
        table.columns.insert(name.into(), column);
        table
    };
    let mut before = Schema::default();
    before.tables.insert(t("par"), with_default("a", "1"));
    before.tables.insert(t("pt"), table_with(&["id"]));
    let mut member = table_with(&[]);
    member.partition_of = Some(PartitionOf {
        parent: t("par"),
        bound: PartitionBound::Default,
        columns: [(
            "b".into(),
            PartitionColumn {
                default: Some("5".into()),
                not_null: false,
            },
        )]
        .into_iter()
        .collect(),
    });
    let mut after = Schema::default();
    after.tables.insert(t("par"), with_default("b", "2"));
    after.tables.insert(t("pt"), member);
    let moved = uid(UidKind::Column, "par.a");
    let named = |column: &str| {
        let mut ids = Plan::ids(&["par", "pt"], &[("par", "id")]);
        ids.columns.insert(moved.clone(), t("par").column(column));
        ids
    };
    let plan = Plan {
        logical: vec![
            p(Change::Column(ColumnChange::RenameColumn {
                uid: moved.clone(),
                table: t("par"),
                from: "a".into(),
                to: "b".into(),
                table_was: None,
            })),
            p(Change::Column(ColumnChange::AlterColumnDefault {
                uid: moved.clone(),
                column: t("par").column("b"),
                from: Some("1".into()),
                to: Some("2".into()),
            })),
            p(Change::Partition(PartitionChange::SetPartitionDefault {
                uid: uid(UidKind::Table, "pt"),
                table: t("pt"),
                parent: t("par"),
                column: "b".into(),
                from: None,
                to: Some("5".into()),
                fallback: None,
            })),
        ],
        before,
        after,
        before_ids: named("a"),
        after_ids: named("b"),
    };
    let (ops, fx, baseline) = plan.analysed(ModuleEdits::InPlace);
    let none = ModuleDeps::new();
    assert_eq!(
        run(&ops, &fx, &baseline, &[0, 1, 2], &none, Checks::ALL),
        []
    );
    assert!(
        run(&ops, &fx, &baseline, &[0, 2, 1], &none, Checks::ALL)
            .iter()
            .any(|v| matches!(v, Violation::Edge { .. }))
    );
}

// One pin per effect the #1965 mutation audit could delete unnoticed (#2091).
// Each is a two-step plan in a valid order that nothing but the named effect
// orders: run backwards, the verifier must refuse it. Deleting the effect
// makes the verifier more permissive and nothing else moves, so these are the
// tests that notice. Each pin's comment names the effect; deleting it fails
// the pin, which `scripts/effect-mutations.py` re-checks.

/// The two-step `plan` is accepted as given and refused backwards.
fn refused_backwards(plan: &Plan) {
    let (ops, fx, baseline) = plan.analysed(ModuleEdits::InPlace);
    let none = ModuleDeps::new();
    assert_eq!(
        run(&ops, &fx, &baseline, &[0, 1], &none, Checks::ALL),
        [],
        "the plan's own order is accepted"
    );
    assert!(
        !run(&ops, &fx, &baseline, &[1, 0], &none, Checks::ALL).is_empty(),
        "backwards is refused"
    );
}

fn one_index(name: &str, column: &str) -> (String, pbps_model::Index) {
    use pbps_model::{Index, IndexColumn, IndexKey, IndexMethod};
    (
        name.to_owned(),
        Index {
            columns: vec![IndexColumn {
                key: IndexKey::Column(column.into()),
                descending: false,
                opclass: None,
                collation: None,
                opclass_parameters: Default::default(),
            }],
            include: vec![],
            unique: false,
            filter: None,
            method: IndexMethod::Btree,
            storage_parameters: Default::default(),
            filegroup: None,
        },
    )
}

fn add_index(table: &str, index: (String, pbps_model::Index)) -> PlannedChange {
    p(Change::Index(IndexChange::AddIndex {
        table: t(table),
        name: index.0.into(),
        index: Box::new(index.1),
        clustered: false,
        rehearsal: None,
    }))
}

fn add_check(table: &str) -> PlannedChange {
    p(Change::Constraint(ConstraintChange::AddCheck {
        table: t(table),
        name: "ck".into(),
        constraint: pbps_model::CheckConstraint {
            expression: "id > 0".into(),
        },
    }))
}

/// `t(id)` before, `will` after, the ids of `columns` on both sides.
fn on_one_table(logical: Vec<PlannedChange>, was: Table, will: Table, columns: &[&str]) -> Plan {
    let (mut before, mut after) = (Schema::default(), Schema::default());
    before.tables.insert(t("t"), was);
    after.tables.insert(t("t"), will);
    let columns: Vec<(&str, &str)> = columns.iter().map(|c| ("t", *c)).collect();
    let ids = Plan::ids(&["t"], &columns);
    Plan {
        logical,
        before,
        after,
        before_ids: ids.clone(),
        after_ids: ids,
    }
}

/// CreateTable: `Exists` of the table a new foreign key references.
#[test]
fn a_new_table_s_foreign_key_waits_for_the_table_it_references() {
    let mut child = table_with(&["id", "pid"]);
    child
        .foreign_keys
        .insert("fk".into(), reference(&["pid"], &["id"]));
    let mut after = Schema::default();
    after.tables.insert(t("p"), table_with(&["id"]));
    after.tables.insert(t("c"), child.clone());
    let create = |name: &str, table: Table| {
        p(Change::Table(TableChange::CreateTable {
            uid: uid(UidKind::Table, name),
            name: t(name),
            table: Box::new(table),
            beside_default: None,
            moves_at_most: None,
        }))
    };
    refused_backwards(&Plan {
        logical: vec![create("p", table_with(&["id"])), create("c", child)],
        before: Schema::default(),
        after,
        before_ids: IdsFile::default(),
        after_ids: Plan::ids(&["p", "c"], &[("p", "id"), ("c", "id"), ("c", "pid")]),
    });
}

/// RenameTable: `Rewrites` of the table, which a step spelling the new name
/// follows.
#[test]
fn a_step_spelling_a_renamed_table_s_new_name_follows_the_rename() {
    let (tid, id, c) = (
        uid(UidKind::Table, "a"),
        uid(UidKind::Column, "a.id"),
        uid(UidKind::Column, "b.c"),
    );
    let mut before = Schema::default();
    before.tables.insert(t("a"), table_with(&["id"]));
    let mut after = Schema::default();
    after.tables.insert(t("b"), table_with(&["id", "c"]));
    let mut before_ids = IdsFile::default();
    before_ids.tables.insert(tid.clone(), t("a"));
    before_ids.columns.insert(id.clone(), t("a").column("id"));
    let mut after_ids = IdsFile::default();
    after_ids.tables.insert(tid.clone(), t("b"));
    after_ids.columns.insert(id, t("b").column("id"));
    after_ids.columns.insert(c.clone(), t("b").column("c"));
    refused_backwards(&Plan {
        logical: vec![
            p(Change::Table(TableChange::RenameTable {
                uid: tid,
                from: t("a"),
                to: t("b"),
                defaults: vec![],
            })),
            p(Change::Column(ColumnChange::AddColumn {
                uid: c,
                table: t("b"),
                name: "c".into(),
                column: Box::new(Column::new(int())),
            })),
        ],
        before,
        after,
        before_ids,
        after_ids,
    });
}

/// AddColumn: `Creates` of the column's values, which fill the table's rows
/// a check then validates. (The column itself, as an object, is the
/// operation's own definition, which no audit can delete.)
#[test]
fn a_check_follows_a_new_column_that_fills_the_rows_it_validates() {
    let mut will = table_with(&["id", "c"]);
    will.checks.insert(
        "ck".into(),
        pbps_model::CheckConstraint {
            expression: "id > 0".into(),
        },
    );
    let mut plan = on_one_table(
        vec![
            p(Change::Column(ColumnChange::AddColumn {
                uid: uid(UidKind::Column, "t.c"),
                table: t("t"),
                name: "c".into(),
                column: Box::new(Column::new(int())),
            })),
            add_check("t"),
        ],
        table_with(&["id"]),
        will,
        &["id", "c"],
    );
    plan.before_ids.columns.remove(&uid(UidKind::Column, "t.c"));
    refused_backwards(&plan);
}

/// AddIndex: `Exists` of the columns it indexes.
#[test]
fn an_index_over_a_new_column_follows_the_column() {
    let mut will = table_with(&["id", "c"]);
    let (name, index) = one_index("ix", "c");
    will.indexes.insert(name.into(), index);
    let mut plan = on_one_table(
        vec![
            p(Change::Column(ColumnChange::AddColumn {
                uid: uid(UidKind::Column, "t.c"),
                table: t("t"),
                name: "c".into(),
                column: Box::new(Column::new(int())),
            })),
            add_index("t", one_index("ix", "c")),
        ],
        table_with(&["id"]),
        will,
        &["id", "c"],
    );
    plan.before_ids.columns.remove(&uid(UidKind::Column, "t.c"));
    refused_backwards(&plan);
}

/// DropColumn: `Absent` of what depends on the column.
#[test]
fn a_column_s_drop_follows_the_drop_of_an_index_over_it() {
    let mut was = table_with(&["id", "c"]);
    let (name, index) = one_index("ix", "c");
    was.indexes.insert(name.into(), index);
    let mut plan = on_one_table(
        vec![
            p(Change::Index(IndexChange::DropIndex {
                table: t("t"),
                name: "ix".into(),
            })),
            p(Change::Column(ColumnChange::DropColumn {
                uid: uid(UidKind::Column, "t.c"),
                column: t("t").column("c"),
            })),
        ],
        was,
        table_with(&["id"]),
        &["id", "c"],
    );
    plan.after_ids.columns.remove(&uid(UidKind::Column, "t.c"));
    refused_backwards(&plan);
}

/// RenameColumn: `Rewrites` of the column, which a step spelling the new
/// name follows.
#[test]
fn an_index_spelling_a_renamed_column_s_new_name_follows_the_rename() {
    let mut will = table_with(&["id", "d"]);
    let (name, index) = one_index("ix", "d");
    will.indexes.insert(name.into(), index);
    let (mut before, mut after) = (Schema::default(), Schema::default());
    before.tables.insert(t("t"), table_with(&["id", "c"]));
    after.tables.insert(t("t"), will);
    let before_ids = Plan::ids(&["t"], &[("t", "id"), ("t", "c")]);
    let mut after_ids = before_ids.clone();
    after_ids
        .columns
        .insert(uid(UidKind::Column, "t.c"), t("t").column("d"));
    refused_backwards(&Plan {
        logical: vec![
            p(Change::Column(ColumnChange::RenameColumn {
                uid: uid(UidKind::Column, "t.c"),
                table: t("t"),
                from: "c".into(),
                to: "d".into(),
                table_was: None,
            })),
            add_index("t", one_index("ix", "d")),
        ],
        before,
        after,
        before_ids,
        after_ids,
    });
}

fn retype_c() -> PlannedChange {
    p(Change::Column(ColumnChange::AlterColumnType {
        uid: uid(UidKind::Column, "t.c"),
        column: t("t").column("c"),
        from: int(),
        to: "bigint".parse().unwrap(),
        from_nullable: false,
        to_nullable: false,
        from_collation: None,
        to_collation: None,
        through_external_partitions: false,
        using: None,
    }))
}

/// AlterColumnType: `Writes` of the column's values, which a check over the
/// table's rows reads.
#[test]
fn a_check_follows_a_retype_that_rewrites_the_values_it_reads() {
    let mut will = table_with(&["id", "c"]);
    will.columns.get_mut("c").unwrap().ty = "bigint".parse().unwrap();
    let mut checked = will.clone();
    checked.checks.insert(
        "ck".into(),
        pbps_model::CheckConstraint {
            expression: "id > 0".into(),
        },
    );
    refused_backwards(&on_one_table(
        vec![retype_c(), add_check("t")],
        table_with(&["id", "c"]),
        checked,
        &["id", "c"],
    ));
}

/// AlterColumnDefault: `Exists` of the column a new default is written for,
/// which follows the column's retype.
#[test]
fn a_new_default_follows_the_retype_of_its_column() {
    let mut will = table_with(&["id", "c"]);
    let c = will.columns.get_mut("c").unwrap();
    c.ty = "bigint".parse().unwrap();
    c.value_source = pbps_model::ValueSource::Default("0".into());
    refused_backwards(&on_one_table(
        vec![
            retype_c(),
            p(Change::Column(ColumnChange::AlterColumnDefault {
                uid: uid(UidKind::Column, "t.c"),
                column: t("t").column("c"),
                from: None,
                to: Some("0".into()),
            })),
        ],
        table_with(&["id", "c"]),
        will,
        &["id", "c"],
    ));
}

fn rebuilt_default_gap() -> Plan {
    let mut before = table_with(&["c"]);
    before.columns.get_mut("c").unwrap().value_source =
        pbps_model::ValueSource::Default("7".into());
    let mut after = before.clone();
    after.columns.get_mut("c").unwrap().ty = "bigint".parse().unwrap();
    let default = |from, to| {
        p(Change::Column(ColumnChange::AlterColumnDefault {
            uid: uid(UidKind::Column, "t.c"),
            column: t("t").column("c"),
            from,
            to,
        }))
    };
    on_one_table(
        vec![
            default(Some("7".into()), None),
            retype_c(),
            default(None, Some("7".into())),
        ],
        before,
        after,
        &["c"],
    )
}

#[test]
fn a_release_gap_has_effect_edges_and_independent_absence_replay() {
    let (ops, fx, baseline) = rebuilt_default_gap().analysed(ModuleEdits::InPlace);
    let declared = ModuleDeps::new();
    for checks in [
        Checks::ALL,
        Checks {
            incarnations: false,
            ..Checks::ALL
        },
    ] {
        let g = graph(ops.as_slice(), &fx, &baseline, &declared, checks);
        assert!(g.edges.iter().any(|e| e.before == 0
            && e.after == 1
            && matches!(e.because, Because::Frees(ObjectKey::Default(_)))));
        assert!(g.edges.iter().any(|e| e.before == 1
            && e.after == 2
            && matches!(e.because, Because::Precedes(ObjectKey::Default(_)))));
        if checks.incarnations {
            assert!(run(&ops, &fx, &baseline, &[0, 1, 2], &declared, checks).is_empty());
        }
        for order in [[1, 0, 2], [0, 2, 1]] {
            let bad = run(&ops, &fx, &baseline, &order, &declared, checks);
            assert!(
                bad.iter().any(|v| matches!(v,
                Violation::StillPresent { operation, key: ObjectKey::Default(_) }
                    if *operation == ops.as_slice()[1].id())),
                "{order:?}: {bad:?}"
            );
        }
    }
}

#[test]
fn a_release_gap_requires_separate_halves_and_otherwise_keeps_the_order() {
    let mut plan = rebuilt_default_gap();
    let release = plan.logical[0].clone();
    let retype = plan.logical[1].clone();
    let restore = plan.logical[2].clone();
    let combined = p(Change::Column(ColumnChange::AlterColumnDefault {
        uid: uid(UidKind::Column, "t.c"),
        column: t("t").column("c"),
        from: Some("7".into()),
        to: Some("7".into()),
    }));
    for logical in [
        vec![retype.clone()],
        vec![combined.clone(), retype.clone()],
        vec![retype.clone(), combined],
        vec![release, retype.clone()],
        vec![retype, restore],
    ] {
        plan.logical = logical;
        let (ops, mut fx, baseline) = plan.analysed(ModuleEdits::InPlace);
        // Isolate the conditional requirement: default creates/removes have
        // their own ordinary rules; neither half alone activates this one.
        let with = graph(
            ops.as_slice(),
            &fx,
            &baseline,
            &ModuleDeps::new(),
            Checks::ALL,
        );
        for e in &mut fx {
            e.requires
                .retain(|r| !matches!(r, Requirement::ReleaseGap(_)));
        }
        let without = graph(
            ops.as_slice(),
            &fx,
            &baseline,
            &ModuleDeps::new(),
            Checks::ALL,
        );
        assert_eq!(with.edges, without.edges);
        assert_eq!(with.unmet.len(), without.unmet.len());
    }
}

/// AddUnique: `Reads` of the table's rows.
#[test]
fn a_unique_key_follows_the_rows_it_validates() {
    let mut will = table_with(&["id", "c"]);
    will.unique.insert(
        "u".into(),
        pbps_model::UniqueConstraint {
            columns: vec!["c".into()],
            storage_parameters: Default::default(),
            filegroup: None,
        },
    );
    refused_backwards(&on_one_table(
        vec![
            plain_row("t", 1, &[("c", 1)]),
            p(Change::Constraint(ConstraintChange::AddUnique {
                table: t("t"),
                name: "u".into(),
                constraint: will.unique["u"].clone(),
                clustered: false,
            })),
        ],
        table_with(&["id", "c"]),
        will,
        &["id", "c"],
    ));
}

/// AddCheck: `Reads` of the table's rows.
#[test]
fn a_check_follows_the_rows_it_validates() {
    let mut will = table_with(&["id"]);
    will.checks.insert(
        "ck".into(),
        pbps_model::CheckConstraint {
            expression: "id > 0".into(),
        },
    );
    refused_backwards(&on_one_table(
        vec![plain_row("t", 1, &[]), add_check("t")],
        table_with(&["id"]),
        will,
        &["id"],
    ));
}

/// AddForeignKey: `Is` of the key it references, as the plan leaves it.
#[test]
fn a_foreign_key_follows_the_key_it_references() {
    let key = pbps_model::PrimaryKey {
        name: None,
        columns: vec!["id".into()],
        storage_parameters: Default::default(),
        filegroup: None,
    };
    let mut parent_after = table_with(&["id"]);
    parent_after.primary_key = Some(key.clone());
    let mut child_after = table_with(&["id", "pid"]);
    child_after
        .foreign_keys
        .insert("fk".into(), reference(&["pid"], &["id"]));
    let (mut before, mut after) = (Schema::default(), Schema::default());
    before.tables.insert(t("p"), table_with(&["id"]));
    before.tables.insert(t("c"), table_with(&["id", "pid"]));
    after.tables.insert(t("p"), parent_after);
    after.tables.insert(t("c"), child_after);
    let ids = Plan::ids(&["p", "c"], &[("p", "id"), ("c", "id"), ("c", "pid")]);
    refused_backwards(&Plan {
        logical: vec![
            p(Change::Constraint(ConstraintChange::SetPrimaryKey {
                table: t("p"),
                from: None,
                to: Some(key),
                nonclustered: false,
            })),
            p(Change::Constraint(ConstraintChange::AddForeignKey {
                table: t("c"),
                name: "fk".into(),
                constraint: Box::new(reference(&["pid"], &["id"])),
            })),
        ],
        before,
        after,
        before_ids: ids.clone(),
        after_ids: ids,
    });
}

/// DeleteRow: `Is` of the parent's rows released by the deletes of the rows
/// that reference them.
#[test]
fn a_parent_row_s_delete_follows_the_delete_of_its_child_row() {
    refused_backwards(&parent_and_child(
        &["id"],
        &[],
        &["id", "pid"],
        reference(&["pid"], &["id"]),
        vec![delete("c", 5, &[("pid", 1)]), delete("p", 1, &[])],
    ));
}

/// AlterModule: `Rewrites` of a module edited in place, which a step that
/// needs the module as the plan leaves it follows.
#[test]
fn a_routine_s_public_execution_follows_its_edit_in_place() {
    let id: ModuleId = "app.f(integer)".parse().unwrap();
    let module = |body: &str| Module {
        kind: ModuleKind::Function,
        definition: format!(
            "CREATE FUNCTION app.f(a integer) RETURNS integer AS '{body}' LANGUAGE sql;"
        ),
        description: None,
        options: Default::default(),
    };
    let ModuleId::Routine(routine) = id.clone() else {
        unreachable!("declared as a routine")
    };
    let (mut before, mut after) = (Schema::default(), Schema::default());
    before.modules.insert(id.clone(), module("SELECT a"));
    after.modules.insert(id.clone(), module("SELECT a + 1"));
    refused_backwards(&Plan {
        logical: vec![
            p(Change::Module(ModuleChange::AlterModule {
                id,
                module: Box::new(module("SELECT a + 1")),
            })),
            p(Change::Permission(GrantChange::PublicExecution {
                routine,
                access: pbps_model::PublicAccess::Revoked,
                origin: pbps_model::RoutineOrigin::Rebuilt,
            })),
        ],
        before,
        after,
        before_ids: IdsFile::default(),
        after_ids: IdsFile::default(),
    });
}

/// SetPrimaryKey: `Absent` of the foreign keys into the key it drops. The
/// child table's drop takes the foreign key with it and, unlike a
/// `DropForeignKey`, names no requirement of its own on the key.
#[test]
fn a_primary_key_s_drop_follows_the_drop_of_the_table_whose_key_references_it() {
    let mut plan = parent_and_child(
        &["id"],
        &[],
        &["id", "pid"],
        reference(&["pid"], &["id"]),
        vec![
            p(Change::Table(TableChange::DropTable {
                uid: uid(UidKind::Table, "c"),
                name: t("c"),
                detach_from: None,
            })),
            p(Change::Constraint(ConstraintChange::SetPrimaryKey {
                table: t("p"),
                from: Some(pbps_model::PrimaryKey {
                    name: None,
                    columns: vec!["id".into()],
                    storage_parameters: Default::default(),
                    filegroup: None,
                }),
                to: None,
                nonclustered: false,
            })),
        ],
    );
    plan.after.tables.remove(&t("c"));
    plan.after.tables.get_mut(&t("p")).unwrap().primary_key = None;
    plan.after_ids = Plan::ids(&["p"], &[("p", "id")]);
    refused_backwards(&plan);
}

/// DropComputedColumn: `Absent` of what reads the computed column.
#[test]
fn a_computed_column_s_drop_follows_the_drop_of_an_index_over_it() {
    let computed = pbps_model::ComputedColumn {
        expression: "id * 2".into(),
        persisted: true,
        not_null: false,
    };
    let mut was = table_with(&["id"]);
    was.computed.insert("cc".into(), computed.clone());
    let (name, index) = one_index("ix", "cc");
    was.indexes.insert(name.into(), index);
    refused_backwards(&on_one_table(
        vec![
            p(Change::Index(IndexChange::DropIndex {
                table: t("t"),
                name: "ix".into(),
            })),
            p(Change::Column(ColumnChange::DropComputedColumn {
                table: t("t"),
                name: "cc".into(),
                computed,
            })),
        ],
        was,
        table_with(&["id"]),
        &["id"],
    ));
}

#[test]
fn a_before_rewrite_requirement_orders_every_other_rewrite_without_requiring_presence() {
    let id = ModuleId::Named(t("f"));
    let key = ObjectKey::Module(id.clone());
    let logical: Vec<_> = (0..3)
        .map(|_| {
            p(Change::Module(ModuleChange::AlterModule {
                id: id.clone(),
                module: Box::new(Module {
                    kind: ModuleKind::Function,
                    definition: "() RETURNS int AS BEGIN RETURN 1 END".into(),
                    description: None,
                    options: Default::default(),
                }),
            }))
        })
        .collect();
    let ops = Operations::of_plan(&logical, ModuleEdits::InPlace);
    let mut fx = vec![Effects::default(); 3];
    for at in [0, 2] {
        fx[at]
            .rewrites
            .push(Resource::Object(key.clone(), Incarnation::Final));
    }
    fx[1].requires.push(Requirement::BeforeRewrite(key.clone()));
    let base = Baseline::default();
    let declared = ModuleDeps::default();
    for incarnations in [true, false] {
        let checks = Checks {
            incarnations,
            ..Checks::ALL
        };
        let graph = graph(ops.as_slice(), &fx, &base, &declared, checks);
        for at in [0, 2] {
            assert!(graph.edges.iter().any(|e| e.before == 1 && e.after == at));
        }
        assert!(graph.unmet.is_empty());
        assert_eq!(run(&ops, &fx, &base, &[1, 0, 2], &declared, checks), []);
        assert!(
            run(&ops, &fx, &base, &[0, 1, 2], &declared, checks)
                .iter()
                .any(|v| matches!(v, Violation::Edge { .. }))
        );
        let settled = super::Schedule::of_graph(&graph, ops.as_slice())
            .settle_raw(pbps_model::ChangeSet {
                changes: logical.clone(),
            })
            .unwrap();
        assert_eq!(settled.sequence, vec![1, 0, 2]);
    }
    // Only the class-order observer may defer this edge: the shared and
    // final schedule must still reject it if the hook fails to repair it.
    let report =
        super::shadow::Shadowed::from_read_effects(fx.clone()).report(&ops, &base, &declared);
    use super::shadow::{Stage, Verdict, Waiver, judge};
    let pending = judge(ops.as_slice(), &report, Stage::BeforeSchedule);
    assert!(!pending.fails(), "{pending:?}");
    assert!(
        pending
            .0
            .iter()
            .any(|f| f.verdict == Verdict::Waived(Waiver::Scheduled))
    );
    for stage in [Stage::Differ, Stage::Final] {
        let findings = judge(ops.as_slice(), &report, stage);
        assert!(findings.fails(), "{findings:?}");
        assert!(findings.0.iter().any(|f| f.verdict == Verdict::Fail));
    }
    // An ordinary baseline-instance requirement intentionally does not order
    // an in-place rewrite (DEC-1954.4); releasing a binding needs its own term.
    fx[1].requires = vec![Requirement::Is(key.clone(), Incarnation::Base)];
    assert!(
        !graph(ops.as_slice(), &fx, &base, &declared, Checks::ALL)
            .edges
            .iter()
            .any(|e| e.before == 1)
    );
    // No other rewrite makes the ordering requirement vacuous, even if the
    // object is absent; a step's own rewrite must not form a self-edge.
    fx[0] = Effects::default();
    fx[2] = Effects::default();
    fx[1].requires = vec![Requirement::BeforeRewrite(key.clone())];
    fx[1]
        .rewrites
        .push(Resource::Object(key, Incarnation::Final));
    let graph = graph(ops.as_slice(), &fx, &base, &declared, Checks::ALL);
    assert!(graph.edges.is_empty());
    assert!(graph.unmet.is_empty());
    assert_eq!(verify(ops.as_slice(), &fx, &base, &declared), []);
}

#[path = "retirement_tests.rs"]
mod retirement;
