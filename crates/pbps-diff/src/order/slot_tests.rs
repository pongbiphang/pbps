//! Name slots on the negatives #1964 names, and the guard checks that show
//! each one needs what it uses.

use std::collections::BTreeSet;

use pbps_dialect::slots::{CatalogFacts, Namespace, SlotKey};
use pbps_dialect::{Dialect, DialectError, MinimalDialect, Statement};
use pbps_model::ColumnChange;
use pbps_model::ConstraintChange;
use pbps_model::IndexChange;
use pbps_model::ModuleChange;
use pbps_model::PartitionChange;
use pbps_model::TableChange;
use pbps_model::operation::{Operations, OwnerError, PlanOwners, Snapshot, effects};
use pbps_model::plan_names::PlanNames;
use pbps_model::{
    Change, IdsFile, ModuleDeps, PlannedChange, Schema, Strategy, Table, TableName, Uid, UidKind,
};

use super::edges::Baseline;
use super::slots::{
    Skipped, SlotEdge, SlotEffects, SlotViolation, Slots, Unknowns, analyse, carried, edges, verify,
};

/// An engine that renames across schemas in two statements, through the
/// table's old name in the new schema, as PostgreSQL's `SET SCHEMA` and SQL
/// Server's `TRANSFER` do. `exact` is whether it compares names by their
/// spelling (PostgreSQL) or under a collation (SQL Server).
pub(super) struct Slotted {
    pub(super) exact: bool,
}

impl Dialect for Slotted {
    fn declares_a_constraint(&self, module: &pbps_model::Module) -> bool {
        module.kind == pbps_model::ModuleKind::Trigger && module.definition == "CONSTRAINT"
    }
    fn name(&self) -> &'static str {
        if self.exact { "exact" } else { "collated" }
    }
    fn compares_names_exactly(&self) -> bool {
        self.exact
    }
    fn intermediate_tables(
        &self,
        change: &Change,
        strategy: Strategy,
    ) -> Result<Vec<TableName>, DialectError> {
        let statements = (|| -> Result<Vec<Statement>, DialectError> {
            if let Change::Table(TableChange::RenameTable { from, to, .. }) = change
                && from.schema != to.schema
            {
                let stop = TableName::new(to.schema.clone(), from.name.clone());
                return Ok(vec![
                    Statement::new(format!("move {from}", from = from.shown()))
                        .renaming(from.clone(), stop.clone()),
                    Statement::new(format!("rename {stop}", stop = stop.shown()))
                        .renaming(stop, to.clone()),
                ]);
            }
            MinimalDialect
                .intermediate_tables(change, strategy)
                .map(|_| Vec::new())
        })()?;
        Ok(pbps_dialect::lower::intermediate_tables(&statements))
    }

    pbps_dialect::answers_of!(
        MinimalDialect =>
        normalize_type, type_change_risk, fold_ident, quote_ident, lexicon, validate_table,
        transaction_framing, probe_framing, implied_grants, retype_dependents,
        enum_rebuild_dependents, recollate_dependents, nullability_dependents,
        foreign_key_types_compatible, holds_descriptions, records_conversions,
        type_change_needs_using, collation_change_risk, generated_table_parts, creation_inline,
        scratch_text_edges_are_guesses, generation_column_names, generation_table_name_only,
        validate_module, trigger_table_is_in_text, shares_namespace_with_tables,
        trigger_names_are_database_wide, overloads, relations_have_row_types,
        indexes_share_namespace_with_tables, constraints_share_namespace_with_tables,
        keys_claim_index_name, generated_constraint_names, implicit_relation_names,
        unnamed_primary_key_name, identity_sequence_name, companion_type_names,
        clones_to_partitions, implicit_relation_fallbacks, bare_name_rank, rebound_modules,
        schema_bound_teardown, stale_names, ungates_a_restated_trigger, manages_roles,
        changes_numbering, refuses_dropping_last_column, module_edit, alters_modules_in_place,
        rebuilds_tables, needs_table_rebuild, rebuild_performs, rebuild_heads, binds_foreign_keys_to_an_index,
        has_extensions, manages_row_security, puts_checks_back_unvalidated,
        has_cross_database_dependencies, names_relations_in_literals, filter_binds_expression,
        engine_effects, expression_reads, symbolic_effects, symbolic_facts,
        creates_public_executable_routines, validate_role, validate_partition, intermediate_types,
        preflight, partition_meetings, batch_separator, session_pins, reads_back_at_default,
        declaration_notes, deprecated_types,
        partition_copy_retry, partition_copy_names, unnamed_default_class, replaces_proven_modules,
        retype_stored, rowid_column, resolved_by_name,
    );
}

fn uid(name: &str) -> Uid {
    Uid::derived(UidKind::Table, name, 0)
}
fn name(qualified: &str) -> TableName {
    qualified.parse().unwrap()
}

#[test]
fn a_trigger_handover_is_pending_only_before_the_shared_schedule() {
    use super::shadow::{Stage, Verdict, Waiver, judge_slots};
    use pbps_model::{CheckConstraint, Module, ModuleId, ModuleKind};
    let trigger = ModuleId::Trigger {
        on: name("app.t"),
        name: "audit".into(),
    };
    let module = |definition: &str| Module {
        kind: ModuleKind::Trigger,
        description: None,
        definition: definition.into(),
        options: Default::default(),
    };
    let mut plan = Plan::new(
        &[("t", "app.t")],
        &[("t", "app.t")],
        vec![
            Change::Constraint(ConstraintChange::AddCheck {
                table: name("app.t"),
                name: "audit".into(),
                constraint: CheckConstraint {
                    expression: "id > 0".into(),
                },
            }),
            Change::Module(ModuleChange::AlterModule {
                id: trigger.clone(),
                module: Box::new(module("ORDINARY")),
                edit: pbps_model::ModuleEdit::Rebuild,
                restate: Default::default(),
            }),
        ],
    );
    plan.before.modules.insert(trigger, module("CONSTRAINT"));
    let names = PlanNames::of(&plan.logical, &plan.after_ids).unwrap();
    let owners = PlanOwners::new(names, &plan.before_ids, &plan.after_ids);
    let before = Snapshot {
        schema: &plan.before,
        ids: &plan.before_ids,
    };
    let ops = Operations::of_plan(&plan.logical);
    let dialect = Slotted { exact: true };
    let findings = judge_slots(
        ops.as_slice(),
        &owners,
        before,
        &dialect,
        None,
        Stage::BeforeSchedule,
    );
    assert!(!findings.fails(), "{findings:?}");
    assert!(
        findings
            .0
            .iter()
            .any(|f| f.line.starts_with("scheduled slot held ")
                && f.verdict == Verdict::Waived(Waiver::Scheduled)),
        "{findings:?}"
    );
    for stage in [Stage::Differ, Stage::Final] {
        let findings = judge_slots(ops.as_slice(), &owners, before, &dialect, None, stage);
        assert!(
            findings.fails(),
            "an unsatisfied handover is enforced after scheduling"
        );
        assert!(
            findings
                .0
                .iter()
                .any(|f| f.line.starts_with("slot held ") && f.verdict == Verdict::Fail)
        );
    }
    let ordered = crate::order::reordered_operations(&ops, &[1, 0]);
    assert!(
        !judge_slots(
            ordered.as_slice(),
            &owners,
            before,
            &dialect,
            None,
            Stage::Final
        )
        .fails()
    );
}

/// Tables before and after, by `(uid seed, name)`, and the plan between.
struct Plan {
    logical: Vec<PlannedChange>,
    before: Schema,
    after: Schema,
    before_ids: IdsFile,
    after_ids: IdsFile,
}

impl Plan {
    fn new(before: &[(&str, &str)], after: &[(&str, &str)], changes: Vec<Change>) -> Plan {
        let side = |tables: &[(&str, &str)]| {
            let mut schema = Schema::default();
            let mut ids = IdsFile::default();
            for (seed, at) in tables {
                schema.tables.insert(name(at), Table::default());
                ids.tables.insert(uid(seed), name(at));
            }
            (schema, ids)
        };
        let (before, before_ids) = side(before);
        let (after, after_ids) = side(after);
        Plan {
            logical: changes.into_iter().map(PlannedChange::new).collect(),
            before,
            after,
            before_ids,
            after_ids,
        }
    }

    /// The slot replay over the plan in `order`, with the catalog's facts
    /// where given, and the effects' own replay beside it.
    fn run(
        &self,
        order: &[usize],
        dialect: &(impl Dialect + ?Sized),
        facts: Option<&CatalogFacts>,
    ) -> (Vec<SlotViolation>, Vec<Skipped>, usize) {
        self.run_keeping(order, dialect, facts, Unknowns::Listed)
    }

    /// [`Plan::run`], keeping the unanswered comparisons as `unknowns` says.
    fn run_keeping(
        &self,
        order: &[usize],
        dialect: &(impl Dialect + ?Sized),
        facts: Option<&CatalogFacts>,
        unknowns: Unknowns,
    ) -> (Vec<SlotViolation>, Vec<Skipped>, usize) {
        let logical = Operations::of_plan(&self.logical);
        let names = PlanNames::of(&self.logical, &self.after_ids).unwrap();
        let owners = PlanOwners::new(names, &self.before_ids, &self.after_ids);
        let before = Snapshot {
            schema: &self.before,
            ids: &self.before_ids,
        };
        let after = Snapshot {
            schema: &self.after,
            ids: &self.after_ids,
        };
        let ops = crate::order::reordered_operations(&logical, order);
        let slots = analyse(ops.as_slice(), &owners, before, dialect);
        let (violations, skipped) = verify(
            ops.as_slice(),
            &slots,
            dialect,
            facts,
            &owners,
            before,
            unknowns,
        )
        .unwrap();
        // The effects' replay on the same order: what the slots add to it.
        let fx: Vec<_> = ops
            .iter()
            .map(|op| effects(op, &owners, before, after).unwrap())
            .collect();
        let effect_violations = super::verify::verify(
            ops.as_slice(),
            &fx,
            &Baseline::of(before, &owners).expect("read the test baseline"),
            &ModuleDeps::new(),
        )
        .len();
        (violations, skipped, effect_violations)
    }
}

impl Plan {
    /// The handover edges over the plan in its own order, the catalog's
    /// occupants included as holders (#1957).
    fn handovers(&self, dialect: &(impl Dialect + ?Sized), facts: &CatalogFacts) -> Vec<SlotEdge> {
        let logical = Operations::of_plan(&self.logical);
        let names = PlanNames::of(&self.logical, &self.after_ids).unwrap();
        let owners = PlanOwners::new(names, &self.before_ids, &self.after_ids);
        let before = Snapshot {
            schema: &self.before,
            ids: &self.before_ids,
        };
        let ops = logical.as_slice();
        let slots = analyse(ops, &owners, before, dialect);
        let held = carried(ops, facts, &owners, before, dialect).unwrap();
        edges(&slots, Some(facts), &held)
    }
}

fn finish_fixture<D: Dialect>(
    plan: &Plan,
    dialect: &D,
) -> Result<super::finish::FinishedPlan<D>, super::finish::FinishError> {
    finish_with_modules(plan, dialect, &ModuleDeps::new())
}

fn finish_with_modules<D: Dialect>(
    plan: &Plan,
    dialect: &D,
    modules: &ModuleDeps,
) -> Result<super::finish::FinishedPlan<D>, super::finish::FinishError> {
    use super::finish::{self, Inputs};
    use crate::Side;
    let changes = super::propose(pbps_model::ChangeSet {
        changes: plan.logical.clone(),
    });
    finish::offline(
        super::plan::state(changes),
        Inputs {
            before: Side {
                schema: &plan.before,
                ids: &plan.before_ids,
            },
            after: Side {
                schema: &plan.after,
                ids: &plan.after_ids,
            },
            modules,
        },
        dialect,
    )
}

#[test]
fn the_final_stage_refuses_a_broken_effect_owner() {
    use super::finish::FinishError;
    let plan = Plan::new(&[], &[], vec![drop_check_on_undeclared_table()]);
    let error = finish_fixture(&plan, &MinimalDialect)
        .err()
        .expect("the check belongs to an unread table");
    assert!(matches!(
        error,
        FinishError::EffectOwner {
            cause: OwnerError::Unmanaged { .. },
            ..
        }
    ));
    assert!(
        error.to_string().contains("step 0.0 (app.missing)"),
        "{error}"
    );
}

#[test]
fn the_final_stage_refuses_a_vacant_slot_owner_and_reads_an_external_reference() {
    use super::finish::FinishError;
    use pbps_model::{ModuleId, ModuleKind};
    let trigger = Change::Module(ModuleChange::DropModule {
        id: ModuleId::Trigger {
            on: name("app.t"),
            name: "audit".into(),
        },
        kind: ModuleKind::Trigger,
    });
    let vacant = Plan::new(
        &[("t", "app.t")],
        &[],
        vec![drop_table("t", "app.t"), trigger.clone()],
    );
    let error = finish_fixture(&vacant, &MinimalDialect)
        .err()
        .expect("the slot reader cannot find the trigger's former table");
    assert!(matches!(
        error,
        FinishError::SlotOwner {
            cause: OwnerError::Vacant { .. },
            ..
        }
    ));
    let message = error.to_string();
    assert!(
        message.contains("step 1.0") && message.contains("app.t"),
        "{message}"
    );

    let external = Plan::new(&[], &[], vec![trigger]);
    let finished = finish_fixture(&external, &MinimalDialect).unwrap();
    assert_eq!(finished.changes().changes, external.logical);
}

#[test]
fn the_final_stage_replays_the_intermediate_name_even_without_a_handover() {
    use super::finish::FinishError;
    let plan = Plan::new(
        &[("t", "s1.t"), ("held", "s2.t")],
        &[("t", "s2.u"), ("held", "s2.t")],
        vec![rename_table("t", "s1.t", "s2.u")],
    );
    let slotted = Slotted { exact: true };
    let (_, names) = slot_analysis(&plan, &slotted);
    assert!(edges(&names, None, &[]).is_empty());
    let error = finish_fixture(&plan, &slotted)
        .err()
        .expect("the intermediate name is still occupied");
    assert!(matches!(error, FinishError::Replay(_)));
    assert!(error.to_string().contains("passes through s2.t"), "{error}");

    let (_, unavailable) = slot_analysis(&plan, &MinimalDialect);
    assert_eq!(unavailable.effects_with_unread().1.unlowered.len(), 1);
    let finished = finish_fixture(&plan, &MinimalDialect).unwrap();
    assert_eq!(finished.changes().changes, plan.logical);
}

#[test]
fn the_final_stage_refuses_a_repaired_order_with_a_held_intermediate_slot() {
    use pbps_model::{Module, ModuleKind};
    let view = |name: &str| {
        Change::Module(ModuleChange::CreateModule {
            id: name.parse().unwrap(),
            module: Box::new(Module {
                kind: ModuleKind::View,
                description: None,
                definition: "SELECT 1".into(),
                options: Default::default(),
            }),
        })
    };
    let fixture = |before: &[(&str, &str)], after: &[(&str, &str)]| {
        Plan::new(
            before,
            after,
            vec![
                view("app.consumer"),
                rename_table("t", "s1.t", "s2.u"),
                view("app.provider"),
            ],
        )
    };
    let modules = ModuleDeps::from([(
        "app.consumer".parse().unwrap(),
        ["app.provider".parse().unwrap()].into_iter().collect(),
    )]);
    let dialect = Slotted { exact: true };
    let clear = fixture(&[("t", "s1.t")], &[("t", "s2.u")]);
    let finished = finish_with_modules(&clear, &dialect, &modules).unwrap();
    assert_eq!(
        finished.changes().changes,
        [
            clear.logical[1].clone(),
            clear.logical[2].clone(),
            clear.logical[0].clone(),
        ]
    );

    let held = fixture(
        &[("t", "s1.t"), ("held", "s2.t")],
        &[("t", "s2.u"), ("held", "s2.t")],
    );
    let error = finish_with_modules(&held, &dialect, &modules)
        .err()
        .unwrap();
    assert!(matches!(error, super::finish::FinishError::Replay(_)));
    assert!(error.to_string().contains("passes through s2.t"), "{error}");
}

/// Round 2 of #3135: a repair keeps the catalog's carried handovers. The
/// rename takes the name the dropped view frees, so it moves behind the drop;
/// it also takes its sequence away from `s1.a_id_seq`, so the view that takes
/// that name has to follow it, though no stated leg says so.
#[test]
fn a_repair_keeps_the_catalogs_carried_handovers() {
    use pbps_model::{Module, ModuleKind};
    let view = || Module {
        kind: ModuleKind::View,
        description: None,
        definition: "SELECT 1".into(),
        options: Default::default(),
    };
    let mut plan = Plan::new(
        &[("a", "s1.a")],
        &[("a", "s2.a")],
        vec![
            Change::Module(ModuleChange::CreateModule {
                id: "s1.a_id_seq".parse().unwrap(),
                module: Box::new(view()),
            }),
            rename_table("a", "s1.a", "s2.a"),
            Change::Module(ModuleChange::DropModule {
                id: "s2.a".parse().unwrap(),
                kind: ModuleKind::View,
            }),
        ],
    );
    plan.before.modules.insert("s2.a".parse().unwrap(), view());
    let facts = CatalogFacts {
        occupants: vec![occupant("s1.a_id_seq", "s1.a", None)],
        ..Default::default()
    };
    let dialect = Slotted { exact: true };
    let none = ModuleDeps::new();
    let done = finish_connected(&plan, &dialect, &none, &facts).unwrap();
    assert_eq!(
        done.changes().changes,
        [
            plan.logical[2].clone(),
            plan.logical[1].clone(),
            plan.logical[0].clone(),
        ]
    );

    // Negative: without the occupant the new view is free, and it keeps its
    // place ahead of the moving steps.
    let free = finish_connected(&plan, &dialect, &none, &CatalogFacts::default()).unwrap();
    assert_eq!(
        free.changes().changes,
        [
            plan.logical[0].clone(),
            plan.logical[2].clone(),
            plan.logical[1].clone(),
        ]
    );
}

fn finish_connected<D: Dialect>(
    plan: &Plan,
    dialect: &D,
    modules: &ModuleDeps,
    facts: &CatalogFacts,
) -> Result<super::finish::FinishedPlan<D>, super::finish::FinishError> {
    use super::finish::{self, Catalog, Inputs};
    use crate::Side;
    let changes = super::propose(pbps_model::ChangeSet {
        changes: plan.logical.clone(),
    });
    finish::connected(
        super::plan::state(changes),
        Inputs {
            before: Side {
                schema: &plan.before,
                ids: &plan.before_ids,
            },
            after: Side {
                schema: &plan.after,
                ids: &plan.after_ids,
            },
            modules,
        },
        dialect,
        Catalog {
            slots: Some(facts),
            membership: None,
            opening: None,
        },
        &[],
    )
}

#[test]
fn a_backward_direct_handover_can_seed_repair() {
    // The trigger and the check use the same catalog namespace without
    // reusing a table spelling in the logical name history.
    use pbps_model::{CheckConstraint, Module, ModuleId, ModuleKind};
    let trigger = ModuleId::Trigger {
        on: name("app.t"),
        name: "audit".into(),
    };
    let mut plan = Plan::new(
        &[("t", "app.t")],
        &[("t", "app.t")],
        vec![
            Change::Constraint(ConstraintChange::AddCheck {
                table: name("app.t"),
                name: "audit".into(),
                constraint: CheckConstraint {
                    expression: "id > 0".into(),
                },
            }),
            Change::Module(ModuleChange::DropModule {
                id: trigger.clone(),
                kind: ModuleKind::Trigger,
            }),
        ],
    );
    plan.before.modules.insert(
        trigger,
        Module {
            kind: ModuleKind::Trigger,
            definition: "CONSTRAINT".into(),
            description: None,
            options: Default::default(),
        },
    );
    let dialect = Slotted { exact: true };
    let (_, slots) = slot_analysis(&plan, &dialect);
    assert!(
        super::slots::stated_handovers(&slots, None)
            .iter()
            .any(|edge| (edge.before, edge.after) == (1, 0))
    );
    let done = finish_fixture(&plan, &dialect).unwrap();
    assert_eq!(
        done.changes().changes,
        [plan.logical[1].clone(), plan.logical[0].clone()]
    );
}

fn slot_analysis(plan: &Plan, dialect: &impl Dialect) -> (Operations, Slots) {
    let names = PlanNames::of(&plan.logical, &plan.after_ids).unwrap();
    let owners = PlanOwners::new(names, &plan.before_ids, &plan.after_ids);
    let before = Snapshot {
        schema: &plan.before,
        ids: &plan.before_ids,
    };
    let ops = Operations::of_plan(&plan.logical);
    let slots = analyse(ops.as_slice(), &owners, before, dialect);
    (ops, slots)
}

fn drop_check_on_undeclared_table() -> Change {
    Change::Constraint(ConstraintChange::DropCheck {
        table: name("app.missing"),
        name: "ck".into(),
    })
}

#[test]
fn unread_names_refuse_complete_slot_access_and_keep_row_positions() {
    let plan = Plan::new(
        &[("t", "app.t")],
        &[],
        vec![drop_check_on_undeclared_table(), drop_table("t", "app.t")],
    );
    let (ops, slots) = slot_analysis(&plan, &MinimalDialect);
    let step = &ops.as_slice()[0];
    let refused = slots.effects().expect_err("an unread owner refuses access");
    assert_eq!(
        refused.unowned,
        &[(
            step.id(),
            OwnerError::Unmanaged {
                name: name("app.missing").shown().to_string(),
                spelling: step.origin().spelling(),
            },
        )]
    );
    assert!(refused.unlowered.is_empty());

    let (rows, unread) = slots.effects_with_unread();
    assert_eq!(unread.unowned, refused.unowned);
    assert_eq!(unread.unlowered, refused.unlowered);
    assert_eq!(rows.len(), ops.len());
    assert_eq!(rows[0], SlotEffects::default());
    assert!(!rows[1].releases.is_empty());
}

#[test]
fn failed_lowering_refuses_complete_slot_access_with_the_step_id() {
    let plan = Plan::new(
        &[("t", "s1.t")],
        &[("t", "s2.u")],
        vec![rename_table("t", "s1.t", "s2.u")],
    );
    // A schema move asks for lowering, which MinimalDialect refuses.
    let (ops, slots) = slot_analysis(&plan, &MinimalDialect);
    let refused = slots.effects().expect_err("failed lowering refuses access");
    assert_eq!(refused.unlowered, &[ops.as_slice()[0].id()]);
    assert!(refused.unowned.is_empty());

    let (rows, unread) = slots.effects_with_unread();
    assert_eq!(unread.unlowered, refused.unlowered);
    assert_eq!(unread.unowned, refused.unowned);
    assert_eq!(rows.len(), ops.len());
    assert!(!rows[0].claims.is_empty());
    assert!(!rows[0].releases.is_empty());
    assert!(rows[0].intermediate.is_empty());
}

#[test]
fn readable_steps_supply_the_same_slot_rows_through_both_doors() {
    let plan = Plan::new(
        &[("t", "s1.t")],
        &[("t", "s2.u")],
        vec![rename_table("t", "s1.t", "s2.u")],
    );
    let (ops, slots) = slot_analysis(&plan, &Slotted { exact: true });
    let complete = slots.effects().expect("every step is readable");
    let (rows, unread) = slots.effects_with_unread();
    assert_eq!(complete, rows);
    assert_eq!(rows.len(), ops.len());
    assert_eq!(rows[0].intermediate.len(), 1);
    assert!(unread.unowned.is_empty());
    assert!(unread.unlowered.is_empty());
}

#[test]
fn replacing_slot_rows_keeps_both_unread_lists_and_catalog_owners() {
    let plan = Plan::new(
        &[("t", "s1.t")],
        &[("t", "s2.u")],
        vec![
            rename_table("t", "s1.t", "s2.u"),
            drop_check_on_undeclared_table(),
        ],
    );
    let (ops, mut slots) = slot_analysis(&plan, &MinimalDialect);
    let (rows, unread) = slots.effects_with_unread();
    assert_eq!(unread.unowned[0].0, ops.as_slice()[1].id());
    assert_eq!(unread.unlowered, &[ops.as_slice()[0].id()]);
    let unowned = unread.unowned.to_vec();
    let unlowered = unread.unlowered.to_vec();
    let (slot, holder) = rows[0].releases[0].clone();
    let mut replacement = rows.to_vec();
    replacement.reverse();
    slots.catalog_owned.insert(slot.clone(), holder.clone());

    let slots = slots.with_effects(replacement.clone());
    let (rows, unread) = slots.effects_with_unread();
    assert_eq!(rows, replacement);
    assert_eq!(slots.catalog_owned, [(slot, holder)].into());
    assert_eq!(unread.unowned, unowned);
    assert_eq!(unread.unlowered, unlowered);

    // The rebuild refusal formats both lists in this order.
    assert_eq!(
        format!("{:?} {:?}", unread.unowned, unread.unlowered),
        format!("{unowned:?} {unlowered:?}")
    );
}

/// A catalog occupant at `at` (`schema.name`) that belongs to `owner`.
fn occupant(at: &str, owner: &str, column: Option<&str>) -> pbps_dialect::slots::Occupant {
    let at = name(at);
    pbps_dialect::slots::Occupant {
        slot: SlotKey {
            namespace: Namespace::Relations(at.schema),
            name: at.name,
        },
        kind: "sequence".into(),
        owner: Some(name(owner)),
        column: column.map(Into::into),
    }
}

fn drop_table(seed: &str, at: &str) -> Change {
    Change::Table(TableChange::DropTable {
        uid: uid(seed),
        name: name(at),
        detach_from: None,
    })
}
fn rename_table(seed: &str, from: &str, to: &str) -> Change {
    Change::Table(TableChange::RenameTable {
        uid: uid(seed),
        from: name(from),
        to: name(to),
        defaults: Vec::new(),
    })
}

fn held(violations: &[SlotViolation]) -> Vec<String> {
    violations
        .iter()
        .map(|v| match v {
            SlotViolation::MissingInput { slot, .. } => format!("input {slot}"),
            SlotViolation::Held { slot, .. } => format!("held {slot}"),
            SlotViolation::IntermediateHeld { slot, .. } => format!("intermediate {slot}"),
            SlotViolation::Edge { slot, .. } => format!("edge {slot}"),
            SlotViolation::Contested { slot, .. } => format!("contested {slot}"),
        })
        .collect()
}

/// A rename into a name the plan frees runs after the drop that frees it.
/// The other order claims a name still held, and the slots refuse it by
/// name. The effects alone do not: a name is not an identity, so nothing in
/// them orders the two (the guard check).
#[test]
fn a_rename_into_a_name_still_held_is_refused() {
    let plan = Plan::new(
        &[("a", "app.a"), ("b", "app.b")],
        &[("a", "app.b")],
        vec![
            drop_table("b", "app.b"),
            rename_table("a", "app.a", "app.b"),
        ],
    );
    let exact = Slotted { exact: true };
    let (ok, _, _) = plan.run(&[0, 1], &exact, None);
    assert!(ok.is_empty(), "{ok:?}");
    let (wrong, _, effect_violations) = plan.run(&[1, 0], &exact, None);
    assert_eq!(held(&wrong), ["held app.b", "edge app.b"], "{wrong:?}");
    assert_eq!(effect_violations, 0, "the guard: only the slots see it");
}

#[test]
fn a_lasting_slot_collision_is_waived_but_a_late_release_fails() {
    use super::shadow::{Stage, Verdict, Waiver, judge_slots};
    let plan = Plan::new(
        &[("a", "app.a"), ("b", "app.b")],
        &[("a", "app.b")],
        vec![
            drop_table("b", "app.b"),
            rename_table("a", "app.a", "app.b"),
        ],
    );
    let names = PlanNames::of(&plan.logical, &plan.after_ids).unwrap();
    let owners = PlanOwners::new(names, &plan.before_ids, &plan.after_ids);
    let before = Snapshot {
        schema: &plan.before,
        ids: &plan.before_ids,
    };
    let logical = Operations::of_plan(&plan.logical);
    let ops = crate::order::reordered_operations(&logical, &[1, 0]);
    let exact = Slotted { exact: true };
    let judge = |ops| judge_slots(ops, &owners, before, &exact, None, Stage::Final);
    let lasting = judge(&ops.as_slice()[..1]);
    assert!(!lasting.fails(), "{lasting:?}");
    assert!(
        lasting
            .0
            .iter()
            .any(|f| f.line.starts_with("slot contested ")
                && f.verdict == Verdict::Waived(Waiver::Contested))
    );

    let late = judge(ops.as_slice());
    assert!(late.fails(), "{late:?}");
    assert!(
        late.0
            .iter()
            .any(|f| f.line.starts_with("slot held ") && f.verdict == Verdict::Fail)
    );
}

/// A move to another schema passes through its old name there between its
/// two statements. A table that still holds that name refuses the move at
/// that statement, though neither end of the move is held: only the
/// statement-level check sees it (the guard check clears the lowering's
/// intermediate names and watches the negative pass).
#[test]
fn a_claim_on_an_intermediate_name_held_at_that_statement_is_refused() {
    let plan = Plan::new(
        &[("x", "s1.x"), ("y", "s2.x")],
        &[("x", "s2.z")],
        vec![drop_table("y", "s2.x"), rename_table("x", "s1.x", "s2.z")],
    );
    let exact = Slotted { exact: true };
    let (ok, _, _) = plan.run(&[0, 1], &exact, None);
    assert!(ok.is_empty(), "{ok:?}");
    let (wrong, _, _) = plan.run(&[1, 0], &exact, None);
    assert_eq!(held(&wrong), ["intermediate s2.x"], "{wrong:?}");

    // The guard: without the lowering's intermediate names, nothing refuses.
    let logical = Operations::of_plan(&plan.logical);
    let names = PlanNames::of(&plan.logical, &plan.after_ids).unwrap();
    let owners = PlanOwners::new(names, &plan.before_ids, &plan.after_ids);
    let before = Snapshot {
        schema: &plan.before,
        ids: &plan.before_ids,
    };
    let ops = crate::order::reordered_operations(&logical, &[1, 0]);
    let slots = analyse(ops.as_slice(), &owners, before, &exact);
    let (rows, _) = slots.effects_with_unread();
    let mut rows = rows.to_vec();
    for fx in &mut rows {
        fx.intermediate.clear();
    }
    let slots = slots.with_effects(rows);
    let (unguarded, _) = verify(
        ops.as_slice(),
        &slots,
        &exact,
        None,
        &owners,
        before,
        Unknowns::Listed,
    )
    .unwrap();
    assert!(unguarded.is_empty(), "{unguarded:?}");
}

/// On an engine that compares names under a collation, two spellings the
/// catalog reports alike are one name: a rename into `ab` waits for the drop
/// of `Ab`. Without the fact the check is skipped and says so; it never reads
/// absence as "different names". With the catalog's word that they differ,
/// nothing is refused and nothing skipped.
#[test]
fn spellings_the_catalog_reports_alike_are_one_slot() {
    let plan = Plan::new(
        &[("ab", "app.Ab"), ("cd", "app.cd")],
        &[("cd", "app.ab")],
        vec![
            drop_table("ab", "app.Ab"),
            rename_table("cd", "app.cd", "app.ab"),
        ],
    );
    let collated = Slotted { exact: false };
    let key = |n: &str| SlotKey {
        namespace: Namespace::Relations("app".into()),
        name: n.into(),
    };
    let compared: BTreeSet<SlotKey> = ["Ab", "ab", "cd"].into_iter().map(key).collect();
    let alike = CatalogFacts {
        compared: compared.clone(),
        alike: [(key("Ab"), key("ab"))].into_iter().collect(),
        ..CatalogFacts::default()
    };
    let (ok, _, _) = plan.run(&[0, 1], &collated, Some(&alike));
    assert!(ok.is_empty(), "{ok:?}");
    let (wrong, skipped, _) = plan.run(&[1, 0], &collated, Some(&alike));
    assert_eq!(held(&wrong), ["held app.ab", "edge app.Ab"], "{wrong:?}");
    assert!(skipped.is_empty(), "{skipped:?}");

    // No fact: skipped and reported, never passed as distinct.
    let (unknown, skipped, _) = plan.run(&[1, 0], &collated, None);
    assert!(unknown.is_empty(), "{unknown:?}");
    assert_eq!(
        skipped
            .iter()
            .map(|s| format!("{} beside {}", s.claimed, s.held))
            .collect::<Vec<_>>(),
        ["app.ab beside app.Ab"]
    );

    // The catalog compared them and found them different.
    let different = CatalogFacts {
        compared,
        ..CatalogFacts::default()
    };
    let (clear, skipped, _) = plan.run(&[1, 0], &collated, Some(&different));
    assert!(
        clear.is_empty() && skipped.is_empty(),
        "{clear:?} {skipped:?}"
    );

    // The guard: an engine that compares exactly reads them as two names.
    let (exact, skipped, _) = plan.run(&[1, 0], &Slotted { exact: true }, None);
    assert!(
        exact.is_empty() && skipped.is_empty(),
        "{exact:?} {skipped:?}"
    );
}

/// A caller that reads the verdict alone drops the comparisons no fact
/// answers (#3122). The verdict is the same in every order and with or
/// without the catalog's facts: a claim on a name the catalog reports alike
/// is still refused.
#[test]
fn a_verdict_only_replay_drops_unanswered_comparisons_and_keeps_its_verdict() {
    let plan = Plan::new(
        &[("ab", "app.Ab"), ("cd", "app.cd")],
        &[("cd", "app.ab")],
        vec![
            drop_table("ab", "app.Ab"),
            rename_table("cd", "app.cd", "app.ab"),
        ],
    );
    let collated = Slotted { exact: false };
    let key = |n: &str| SlotKey {
        namespace: Namespace::Relations("app".into()),
        name: n.into(),
    };
    let alike = CatalogFacts {
        compared: ["Ab", "ab", "cd"].into_iter().map(key).collect(),
        alike: [(key("Ab"), key("ab"))].into_iter().collect(),
        ..CatalogFacts::default()
    };
    for order in [[0, 1], [1, 0]] {
        for facts in [None, Some(&alike)] {
            let (listed, _, _) = plan.run(&order, &collated, facts);
            let (dropped, skipped, _) =
                plan.run_keeping(&order, &collated, facts, Unknowns::Dropped);
            assert_eq!(dropped, listed, "{order:?} {facts:?}");
            assert!(skipped.is_empty(), "{order:?}: {skipped:?}");
        }
    }
    let (wrong, _, _) = plan.run_keeping(&[1, 0], &collated, Some(&alike), Unknowns::Dropped);
    assert_eq!(held(&wrong), ["held app.ab", "edge app.Ab"], "{wrong:?}");

    // Negative: the listed replay of the same order without facts still
    // names the comparison it could not make.
    let (_, skipped, _) = plan.run(&[1, 0], &collated, None);
    assert_eq!(skipped.len(), 1, "{skipped:?}");
}

/// The evidence orders a name's first holder before every other claim, and
/// every other release before its last holder. Objects that take the name and
/// give it up again in between have no place the evidence fixes, and get no
/// edge from position: here `b` and `d` each borrow `app.t` between `a` and
/// `c`, in either order, and only the two ends are ordered against them.
#[test]
fn only_the_first_and_last_holders_of_a_name_are_ordered_by_evidence() {
    let plan = Plan::new(
        &[
            ("a", "app.t"),
            ("b", "app.b"),
            ("c", "app.c"),
            ("d", "app.d"),
        ],
        &[("b", "app.b2"), ("c", "app.t"), ("d", "app.d2")],
        vec![
            drop_table("a", "app.t"),
            rename_table("b", "app.b", "app.t"),
            rename_table("b", "app.t", "app.b2"),
            rename_table("d", "app.d", "app.t"),
            rename_table("d", "app.t", "app.d2"),
            rename_table("c", "app.c", "app.t"),
        ],
    );
    let exact = Slotted { exact: true };
    let logical = Operations::of_plan(&plan.logical);
    let names = PlanNames::of(&plan.logical, &plan.after_ids).unwrap();
    let owners = PlanOwners::new(names, &plan.before_ids, &plan.after_ids);
    let before = Snapshot {
        schema: &plan.before,
        ids: &plan.before_ids,
    };
    let slots = analyse(logical.as_slice(), &owners, before, &exact);
    let found: Vec<(usize, usize)> = edges(&slots, None, &[])
        .into_iter()
        .filter(|e| e.slot.name == "t")
        .map(|e| (e.before, e.after))
        .collect();
    // `a` gives `t` up before anyone takes it; `b` and `d` give it up before
    // `c`, the last holder, takes it. Nothing orders `b` against `d`.
    assert_eq!(found, [(0, 1), (0, 3), (0, 5), (2, 5), (4, 5)], "{found:?}");
    for order in [[0, 1, 2, 3, 4, 5], [0, 3, 4, 1, 2, 5]] {
        let (ok, _, _) = plan.run(&order, &exact, None);
        assert!(ok.is_empty(), "{order:?}: {ok:?}");
    }
    // `c` takes the name while `d` still holds it.
    let (wrong, _, _) = plan.run(&[0, 1, 2, 3, 5, 4], &exact, None);
    assert_eq!(held(&wrong), ["held app.t", "edge app.t"], "{wrong:?}");
}

/// Two objects that take one name and never give it up collide in the
/// declarations, which no order fixes: recorded as contested, which is the
/// loader's to refuse (`check_constraint_names`), never as an order's
/// violation.
#[test]
fn a_name_two_objects_keep_is_contested_not_misordered() {
    let plan = Plan::new(
        &[("t", "app.t")],
        &[("t", "app.t")],
        vec![
            Change::Constraint(ConstraintChange::AddCheck {
                table: name("app.t"),
                name: "shared".into(),
                constraint: pbps_model::CheckConstraint {
                    expression: "true".into(),
                },
            }),
            Change::Constraint(ConstraintChange::AddUnique {
                table: name("app.t"),
                name: "shared".into(),
                constraint: pbps_model::UniqueConstraint {
                    columns: Vec::new(),
                    storage_parameters: Default::default(),
                    filegroup: None,
                },
                clustered: false,
            }),
        ],
    );
    let (found, _, _) = plan.run(&[0, 1], &Slotted { exact: true }, None);
    assert_eq!(held(&found), ["contested app.shared"], "{found:?}");
}

/// A catalog occupant that belongs to a column, a SQL Server default
/// constraint here, leaves at the step that changes that column's default.
/// A table created at its name waits for that step. Where no step touches the
/// column, the name is held whatever the order: contested, not misordered.
#[test]
fn a_columns_default_constraint_leaves_with_the_columns_default() {
    let column_uid = Uid::derived(UidKind::Column, "app.t.c", 0);
    let mut plan = Plan::new(
        &[("t", "app.t")],
        &[("t", "app.t"), ("n", "app.DF_t_c")],
        vec![
            Change::Column(ColumnChange::AlterColumnDefault {
                uid: column_uid.clone(),
                column: name("app.t").column("c"),
                from: Some("1".into()),
                to: None,
            }),
            Change::Table(TableChange::CreateTable {
                uid: uid("n"),
                name: name("app.DF_t_c"),
                table: Box::default(),
                beside_default: None,
                moves_at_most: None,
            }),
        ],
    );
    for (schema, ids) in [
        (&mut plan.before, &mut plan.before_ids),
        (&mut plan.after, &mut plan.after_ids),
    ] {
        schema
            .tables
            .get_mut(&name("app.t"))
            .unwrap()
            .columns
            .insert("c".into(), pbps_model::Column::new("int".parse().unwrap()));
        ids.columns
            .insert(column_uid.clone(), name("app.t").column("c"));
    }
    let facts = CatalogFacts {
        occupants: vec![pbps_dialect::slots::Occupant {
            slot: SlotKey {
                namespace: Namespace::Relations("app".into()),
                name: "DF_t_c".into(),
            },
            kind: "default constraint".into(),
            owner: Some(name("app.t")),
            column: Some("c".into()),
        }],
        ..CatalogFacts::default()
    };
    let exact = Slotted { exact: true };
    let (ok, _, _) = plan.run(&[0, 1], &exact, Some(&facts));
    assert!(ok.is_empty(), "{ok:?}");
    let (wrong, _, _) = plan.run(&[1, 0], &exact, Some(&facts));
    assert_eq!(held(&wrong), ["held app.DF_t_c"], "{wrong:?}");

    // Nothing takes the default away: no order frees the name.
    plan.logical.remove(0);
    let (kept, _, _) = plan.run(&[0], &exact, Some(&facts));
    assert_eq!(held(&kept), ["contested app.DF_t_c"], "{kept:?}");
}

/// Review of #2052: a table's columns and its indexes are two namespaces, so
/// a column renamed to the name of an index the plan drops later is not a
/// claim on a held name.
#[test]
fn a_column_and_an_index_of_one_table_do_not_share_a_name() {
    let column_uid = Uid::derived(UidKind::Column, "app.t.a", 0);
    let mut plan = Plan::new(
        &[("t", "app.t")],
        &[("t", "app.t")],
        vec![
            Change::Column(ColumnChange::RenameColumn {
                uid: column_uid.clone(),
                table: name("app.t"),
                from: "a".into(),
                to: "ix".into(),
                table_was: None,
            }),
            Change::Index(IndexChange::DropIndex {
                table: name("app.t"),
                name: "ix".into(),
            }),
        ],
    );
    let int = || pbps_model::Column::new("int".parse().unwrap());
    let before = plan.before.tables.get_mut(&name("app.t")).unwrap();
    before.columns.insert("a".into(), int());
    before.indexes.insert(
        "ix".into(),
        pbps_model::Index {
            columns: Vec::new(),
            include: Vec::new(),
            unique: false,
            filter: None,
            method: Default::default(),
            storage_parameters: Default::default(),
            filegroup: None,
        },
    );
    plan.before_ids
        .columns
        .insert(column_uid.clone(), name("app.t").column("a"));
    plan.after
        .tables
        .get_mut(&name("app.t"))
        .unwrap()
        .columns
        .insert("ix".into(), int());
    plan.after_ids
        .columns
        .insert(column_uid, name("app.t").column("ix"));
    let (found, _, _) = plan.run(&[0, 1], &Slotted { exact: true }, None);
    assert!(found.is_empty(), "{found:?}");
}

/// Review of #2052: a table the plan leaves where it is still holds its name,
/// so a move that stops at that name on its way to another is refused there,
/// though no step releases it and the final names do not collide.
#[test]
fn an_unchanged_table_at_a_moves_intermediate_name_refuses_it() {
    let plan = Plan::new(
        &[("x", "s1.x"), ("y", "s2.x")],
        &[("x", "s2.z"), ("y", "s2.x")],
        vec![rename_table("x", "s1.x", "s2.z")],
    );
    let (found, _, _) = plan.run(&[0], &Slotted { exact: true }, None);
    assert_eq!(held(&found), ["intermediate s2.x"], "{found:?}");
}

/// Review of #2052: a named key holds its name twice on SQL Server, among the
/// schema's objects and among its table's indexes. Replacing an index `k`
/// with a key `k`, the key waits for the index's drop.
#[test]
fn a_key_waits_for_the_index_whose_name_it_takes() {
    let mut plan = Plan::new(
        &[("t", "app.t")],
        &[("t", "app.t")],
        vec![
            Change::Index(IndexChange::DropIndex {
                table: name("app.t"),
                name: "k".into(),
            }),
            Change::Constraint(ConstraintChange::AddUnique {
                table: name("app.t"),
                name: "k".into(),
                constraint: pbps_model::UniqueConstraint {
                    columns: Vec::new(),
                    storage_parameters: Default::default(),
                    filegroup: None,
                },
                clustered: false,
            }),
        ],
    );
    plan.before
        .tables
        .get_mut(&name("app.t"))
        .unwrap()
        .indexes
        .insert(
            "k".into(),
            pbps_model::Index {
                columns: Vec::new(),
                include: Vec::new(),
                unique: false,
                filter: None,
                method: Default::default(),
                storage_parameters: Default::default(),
                filegroup: None,
            },
        );
    // `Slotted` answers as SQL Server does: indexes per table, constraints
    // per schema.
    let collated = Slotted { exact: true };
    let (ok, _, _) = plan.run(&[0, 1], &collated, None);
    assert!(ok.is_empty(), "{ok:?}");
    let (wrong, _, _) = plan.run(&[1, 0], &collated, None);
    let found = held(&wrong);
    assert!(
        found.len() == 2
            && found[0].starts_with("held k (Indexes)")
            && found[1].starts_with("edge k (Indexes)"),
        "{found:?}"
    );
}

/// Review of #2052: the catalog's row for a declared trigger is the trigger,
/// which the plan drops: a move that stops at its name afterwards is valid.
#[test]
fn a_dropped_triggers_catalog_row_does_not_hold_its_name() {
    let trigger: pbps_model::ModuleId = "s2.owner.old".parse().unwrap();
    let mut plan = Plan::new(
        &[("old", "s1.old"), ("owner", "s2.owner")],
        &[("old", "s2.new"), ("owner", "s2.owner")],
        vec![
            Change::Module(ModuleChange::DropModule {
                id: trigger.clone(),
                kind: pbps_model::ModuleKind::Trigger,
            }),
            rename_table("old", "s1.old", "s2.new"),
        ],
    );
    plan.before.modules.insert(
        trigger,
        pbps_model::Module {
            kind: pbps_model::ModuleKind::Trigger,
            description: None,
            definition: "after insert as select 1".into(),
            options: Default::default(),
        },
    );
    let facts = CatalogFacts {
        occupants: vec![pbps_dialect::slots::Occupant {
            slot: SlotKey {
                namespace: Namespace::Relations("s2".into()),
                name: "old".into(),
            },
            kind: "sql trigger".into(),
            owner: Some(name("s2.owner")),
            column: None,
        }],
        ..CatalogFacts::default()
    };
    let exact = Slotted { exact: true };
    let (ok, _, _) = plan.run(&[0, 1], &exact, Some(&facts));
    assert!(ok.is_empty(), "{ok:?}");
    let (wrong, _, _) = plan.run(&[1, 0], &exact, Some(&facts));
    assert_eq!(held(&wrong), ["intermediate s2.old"], "{wrong:?}");
}

/// Review of #2052: an unchanged table whose name the engine may compare
/// equal to a move's stop is asked about, not passed over for its spelling:
/// refused where the catalog says they are alike, recorded as skipped where
/// nothing says.
#[test]
fn an_unchanged_name_alike_to_a_moves_stop_is_compared() {
    let plan = Plan::new(
        &[("x", "s1.x"), ("big", "dbo.X")],
        &[("x", "dbo.z"), ("big", "dbo.X")],
        vec![rename_table("x", "s1.x", "dbo.z")],
    );
    let collated = Slotted { exact: false };
    let key = |schema: &str, n: &str| SlotKey {
        namespace: Namespace::Relations(schema.into()),
        name: n.into(),
    };
    let facts = CatalogFacts {
        compared: [key("dbo", "x"), key("dbo", "X"), key("dbo", "z")]
            .into_iter()
            .collect(),
        alike: [(key("dbo", "x"), key("dbo", "X"))].into_iter().collect(),
        ..CatalogFacts::default()
    };
    let (found, _, _) = plan.run(&[0], &collated, Some(&facts));
    assert_eq!(held(&found), ["intermediate dbo.x"], "{found:?}");
    let (none, skipped, _) = plan.run(&[0], &collated, None);
    assert!(none.is_empty(), "{none:?}");
    assert!(
        skipped
            .iter()
            .any(|s| s.claimed == key("dbo", "x") && s.held == key("dbo", "X")),
        "{skipped:?}"
    );
}

/// #1957: a catalog occupant is the first holder of its name. `s1.a`'s move
/// carries its sequence onto `s2.a_id_seq`, which `s2.b`'s sequence holds
/// until `s2.b` moves away: the move waits for that rename, by the catalog's
/// evidence. Negatives: an occupant in another schema hands over nothing the
/// move takes, and on an engine that compares names under a collation, a
/// spelling the catalog did not report alike is not ordered by a guess.
#[test]
fn a_catalog_occupant_hands_its_name_to_what_its_owners_move_lands_there() {
    let plan = Plan::new(
        &[("a", "s1.a"), ("b", "s2.b")],
        &[("a", "s2.a"), ("b", "s3.b")],
        vec![
            rename_table("a", "s1.a", "s2.a"),
            rename_table("b", "s2.b", "s3.b"),
        ],
    );
    let exact = Slotted { exact: true };
    let facts = |held: &str| CatalogFacts {
        occupants: vec![
            occupant("s1.a_id_seq", "s1.a", None),
            occupant(held, "s2.b", None),
        ],
        ..CatalogFacts::default()
    };
    let found: Vec<(usize, usize, String, bool)> = plan
        .handovers(&exact, &facts("s2.a_id_seq"))
        .into_iter()
        .map(|e| (e.before, e.after, e.slot.to_string(), e.catalog))
        .collect();
    assert_eq!(found, [(1, 0, "s2.a_id_seq".to_owned(), true)]);

    // Negatives.
    assert!(
        plan.handovers(&exact, &facts("s9.a_id_seq")).is_empty(),
        "another schema's name is another slot"
    );
    let collated = Slotted { exact: false };
    assert!(
        plan.handovers(&collated, &facts("s2.A_ID_SEQ")).is_empty(),
        "no fact says the two spellings are one name"
    );
    let mut alike = facts("s2.A_ID_SEQ");
    let key = |s: &str| SlotKey {
        namespace: Namespace::Relations("s2".into()),
        name: s.into(),
    };
    alike.alike.insert((key("A_ID_SEQ"), key("a_id_seq")));
    assert_eq!(
        plan.handovers(&collated, &alike)
            .into_iter()
            .map(|e| (e.before, e.after))
            .collect::<Vec<_>>(),
        [(1, 0)],
        "the catalog's word makes them one"
    );
}

/// #1957: an occupant that two steps of the plan may take away has no step
/// the evidence fixes, so it hands its name over by no edge: which one frees
/// it is the engine's walk to say. With one such step, the claim waits for
/// it.
#[test]
fn an_occupant_two_steps_may_free_is_ordered_by_neither() {
    let column_uid = Uid::derived(UidKind::Column, "app.t.c", 0);
    let mut plan = Plan::new(
        &[("t", "app.t")],
        &[("t", "app.t"), ("n", "app.DF_t_c")],
        vec![
            Change::Column(ColumnChange::AlterColumnDefault {
                uid: column_uid.clone(),
                column: name("app.t").column("c"),
                from: Some("1".into()),
                to: None,
            }),
            Change::Table(TableChange::CreateTable {
                uid: uid("n"),
                name: name("app.DF_t_c"),
                table: Box::default(),
                beside_default: None,
                moves_at_most: None,
            }),
        ],
    );
    for (schema, ids) in [
        (&mut plan.before, &mut plan.before_ids),
        (&mut plan.after, &mut plan.after_ids),
    ] {
        schema
            .tables
            .get_mut(&name("app.t"))
            .unwrap()
            .columns
            .insert("c".into(), pbps_model::Column::new("int".parse().unwrap()));
        ids.columns
            .insert(column_uid.clone(), name("app.t").column("c"));
    }
    let facts = CatalogFacts {
        occupants: vec![occupant("app.DF_t_c", "app.t", Some("c"))],
        ..CatalogFacts::default()
    };
    let exact = Slotted { exact: true };
    let found: Vec<(usize, usize, bool)> = plan
        .handovers(&exact, &facts)
        .into_iter()
        .map(|e| (e.before, e.after, e.catalog))
        .collect();
    assert_eq!(found, [(0, 1, true)]);

    // A rename of the same column may take the default away too.
    plan.logical.push(PlannedChange::new(Change::Column(
        ColumnChange::RenameColumn {
            uid: column_uid.clone(),
            table: name("app.t"),
            from: "c".into(),
            to: "d".into(),
            table_was: None,
        },
    )));
    let columns = &mut plan.after.tables.get_mut(&name("app.t")).unwrap().columns;
    let column = columns.shift_remove("c").unwrap();
    columns.insert("d".into(), column);
    plan.after_ids
        .columns
        .insert(column_uid.clone(), name("app.t").column("d"));
    assert!(plan.handovers(&exact, &facts).is_empty());
}

/// #1957: a move to another schema passes through its old name there, which
/// makes it a holder of that name between its two statements: it waits for
/// the drop that frees the name, by the plan's own evidence. Verifying, the
/// statement-level check names the fault, and the edge check does not name it
/// twice.
#[test]
fn a_move_waits_for_what_frees_the_name_it_passes_through() {
    let plan = Plan::new(
        &[("x", "s1.x"), ("y", "s2.x")],
        &[("x", "s2.z")],
        vec![drop_table("y", "s2.x"), rename_table("x", "s1.x", "s2.z")],
    );
    let exact = Slotted { exact: true };
    let found: Vec<(usize, usize, String, bool)> = plan
        .handovers(&exact, &CatalogFacts::default())
        .into_iter()
        .map(|e| (e.before, e.after, e.slot.to_string(), e.catalog))
        .collect();
    assert!(
        found.contains(&(0, 1, "s2.x".to_owned(), false)),
        "{found:?}"
    );
    let (wrong, _, _) = plan.run(&[1, 0], &exact, None);
    assert_eq!(held(&wrong), ["intermediate s2.x"], "{wrong:?}");
}

/// Review of #2119: a step that moves an occupant's table takes it away for
/// certain, and a later rename of the column it belongs to does not make that
/// uncertain: a PostgreSQL column rename keeps its sequence's name. The move
/// into the freed name still waits for the move away.
#[test]
fn a_certain_step_decides_beside_a_column_change_that_only_may() {
    let column_uid = Uid::derived(UidKind::Column, "s2.b.id", 0);
    let mut plan = Plan::new(
        &[("a", "s1.a"), ("b", "s2.b")],
        &[("a", "s2.a"), ("b", "s3.b")],
        vec![
            rename_table("a", "s1.a", "s2.a"),
            rename_table("b", "s2.b", "s3.b"),
            Change::Column(ColumnChange::RenameColumn {
                uid: column_uid.clone(),
                table: name("s3.b"),
                from: "id".into(),
                to: "id2".into(),
                table_was: Some(name("s2.b")),
            }),
        ],
    );
    let int = || pbps_model::Column::new("int".parse().unwrap());
    plan.before
        .tables
        .get_mut(&name("s2.b"))
        .unwrap()
        .columns
        .insert("id".into(), int());
    plan.before_ids
        .columns
        .insert(column_uid.clone(), name("s2.b").column("id"));
    plan.after
        .tables
        .get_mut(&name("s3.b"))
        .unwrap()
        .columns
        .insert("id2".into(), int());
    plan.after_ids
        .columns
        .insert(column_uid, name("s3.b").column("id2"));
    let facts = CatalogFacts {
        occupants: vec![
            occupant("s1.a_id_seq", "s1.a", None),
            occupant("s2.a_id_seq", "s2.b", Some("id")),
        ],
        ..CatalogFacts::default()
    };
    let found: Vec<(usize, usize)> = plan
        .handovers(&Slotted { exact: true }, &facts)
        .into_iter()
        .map(|e| (e.before, e.after))
        .collect();
    assert_eq!(found, [(1, 0)]);
}

/// Review of #2119, round 2: a drop of the sequence's column after its
/// table's move frees the name the sequence landed on, not its own. The
/// move still decides the handover of its own name: a table's move ranks
/// before its column's drop, by kind.
#[test]
fn a_tables_move_frees_its_occupant_before_a_later_drop_of_its_column() {
    let column_uid = Uid::derived(UidKind::Column, "s2.b.id", 0);
    let mut plan = Plan::new(
        &[("a", "s1.a"), ("b", "s2.b")],
        &[("a", "s2.a"), ("b", "s3.b")],
        vec![
            rename_table("a", "s1.a", "s2.a"),
            rename_table("b", "s2.b", "s3.b"),
            Change::Column(ColumnChange::DropColumn {
                uid: column_uid.clone(),
                column: name("s3.b").column("id"),
            }),
        ],
    );
    plan.before
        .tables
        .get_mut(&name("s2.b"))
        .unwrap()
        .columns
        .insert("id".into(), pbps_model::Column::new("int".parse().unwrap()));
    plan.before_ids
        .columns
        .insert(column_uid, name("s2.b").column("id"));
    let facts = CatalogFacts {
        occupants: vec![
            occupant("s1.a_id_seq", "s1.a", None),
            occupant("s2.a_id_seq", "s2.b", Some("id")),
        ],
        ..CatalogFacts::default()
    };
    let found: Vec<(usize, usize)> = plan
        .handovers(&Slotted { exact: true }, &facts)
        .into_iter()
        .map(|e| (e.before, e.after))
        .collect();
    assert_eq!(found, [(1, 0)]);
}

/// A key clone occupies the same schema relation slot as an ordinary index.
fn detach_handover(cyclic: bool) -> (Plan, CatalogFacts) {
    detach_handover_of(cyclic, pbps_model::DetachedKind::PrimaryKey)
}

fn detach_handover_of(cyclic: bool, kind: pbps_model::DetachedKind) -> (Plan, CatalogFacts) {
    use pbps_dialect::slots::Occupant;
    use pbps_model::DetachedName;
    let detach = |seed: &str, wanted: &str| {
        Change::Partition(PartitionChange::DetachPartition {
            uid: uid(seed),
            table: name(&format!("app.{seed}")),
            parent: name("app.p"),
            names: vec![DetachedName {
                kind,
                parent: "p_pk".into(),
                name: Some(wanted.into()),
            }],
            shape: Box::new(Table::default()),
        })
    };
    let tables = [("p", "app.p"), ("a", "app.a"), ("z", "app.z")];
    let plan = Plan::new(
        &tables,
        &tables,
        vec![
            detach("a", "z_pk"),
            detach("z", if cyclic { "a_pk" } else { "released" }),
        ],
    );
    let slot = |name: &str| SlotKey {
        namespace: Namespace::Relations("app".into()),
        name: name.into(),
    };
    let facts = CatalogFacts {
        occupants: ["a", "z"]
            .map(|seed| Occupant {
                slot: slot(&format!("{seed}_pk")),
                kind: "index".into(),
                owner: Some(name(&format!("app.{seed}"))),
                column: None,
            })
            .into(),
        detach_releases: [(slot("a_pk"), uid("a")), (slot("z_pk"), uid("z"))].into(),
        ..CatalogFacts::default()
    };
    (plan, facts)
}

#[test]
fn catalog_clone_releases_order_detaches_before_their_claimants() {
    let dialect = Slotted { exact: true };
    let (plan, facts) = detach_handover(false);
    let edges = plan.handovers(&dialect, &facts);
    assert!(
        edges
            .iter()
            .any(|e| e.before == 1 && e.after == 0 && e.catalog),
        "{edges:?}"
    );
    let mut schedule = super::Schedule::new(2);
    super::slots::schedule(&mut schedule, &edges);
    assert_eq!(schedule.sequence().unwrap(), [1, 0]);
    let (violations, skipped, _) = plan.run(&[1, 0], &dialect, Some(&facts));
    assert!(violations.is_empty(), "{violations:?}");
    assert!(skipped.is_empty());

    // No exact release: ownership alone does not mean a detach renames it.
    let mut kept = facts.clone();
    kept.detach_releases.clear();
    assert!(plan.handovers(&dialect, &kept).is_empty());
    let mut other_owner = facts.clone();
    other_owner
        .detach_releases
        .values_mut()
        .for_each(|owner| *owner = uid("p"));
    assert!(plan.handovers(&dialect, &other_owner).is_empty());
    let mut elsewhere = facts;
    elsewhere.detach_releases = elsewhere
        .detach_releases
        .into_iter()
        .map(|(mut slot, owner)| {
            slot.namespace = Namespace::Relations("archive".into());
            (slot, owner)
        })
        .collect();
    assert!(plan.handovers(&dialect, &elsewhere).is_empty());
}

#[test]
fn the_slot_replay_refuses_a_detach_before_its_catalog_release() {
    let dialect = Slotted { exact: true };
    let (plan, facts) = detach_handover(false);
    let (violations, _, _) = plan.run(&[0, 1], &dialect, Some(&facts));
    assert!(
        violations
            .iter()
            .any(|v| matches!(v, SlotViolation::Held { .. })),
        "{violations:?}"
    );
    let (clear, _, _) = plan.run(&[1, 0], &dialect, Some(&facts));
    assert!(clear.is_empty(), "{clear:?}");

    let (cycle, facts) = detach_handover(true);
    let mut schedule = super::Schedule::new(2);
    super::slots::schedule(&mut schedule, &cycle.handovers(&dialect, &facts));
    assert!(
        schedule.sequence().is_err(),
        "two detaches cannot both claim first"
    );
}

/// An exclusion's clone is an index-backed constraint, so its detach claims the declared name in
/// the schema's relations as a key clone's does (DEC-2448.7): the detach that frees the engine's
/// name goes first, and two that each want the other's cannot be ordered. Negative: with no exact
/// release the order stays open.
#[test]
fn an_exclusion_clone_hands_its_name_over_as_a_key_clone_does() {
    let dialect = Slotted { exact: true };
    let (plan, facts) = detach_handover_of(false, pbps_model::DetachedKind::Exclusion);
    let edges = plan.handovers(&dialect, &facts);
    assert!(
        edges
            .iter()
            .any(|e| e.before == 1 && e.after == 0 && e.catalog),
        "{edges:?}"
    );
    let (violations, _, _) = plan.run(&[0, 1], &dialect, Some(&facts));
    assert!(
        violations
            .iter()
            .any(|v| matches!(v, SlotViolation::Held { .. })),
        "{violations:?}"
    );
    let (clear, _, _) = plan.run(&[1, 0], &dialect, Some(&facts));
    assert!(clear.is_empty(), "{clear:?}");
    let (cycle, facts) = detach_handover_of(true, pbps_model::DetachedKind::Exclusion);
    let mut schedule = super::Schedule::new(2);
    super::slots::schedule(&mut schedule, &cycle.handovers(&dialect, &facts));
    assert!(schedule.sequence().is_err());
    let mut kept = facts.clone();
    kept.detach_releases.clear();
    assert!(plan.handovers(&dialect, &kept).is_empty());
}

/// Owners that answer one table's lookups with a chosen error and everything
/// else as the plan does.
struct Unreadable<'a> {
    inner: &'a dyn pbps_model::operation::Owners,
    table: TableName,
    error: pbps_model::operation::OwnerError,
    reads: std::cell::Cell<usize>,
    only_at: Option<pbps_model::operation::Spelling>,
}

impl pbps_model::operation::Owners for Unreadable<'_> {
    fn managed_type(
        &self,
        name: &pbps_model::TypeRef,
        spelling: pbps_model::operation::Spelling,
    ) -> Result<Uid, pbps_model::operation::OwnerError> {
        self.inner.managed_type(name, spelling)
    }
    fn table(
        &self,
        name: &TableName,
        spelling: pbps_model::operation::Spelling,
    ) -> Result<Uid, pbps_model::operation::OwnerError> {
        if *name == self.table && self.only_at.is_none_or(|at| at == spelling) {
            self.reads.set(self.reads.get() + 1);
            return Err(self.error.clone());
        }
        self.inner.table(name, spelling)
    }
    fn column(
        &self,
        column: &pbps_model::ColumnRef,
        spelling: pbps_model::operation::Spelling,
    ) -> Result<Uid, pbps_model::operation::OwnerError> {
        self.inner.column(column, spelling)
    }
    fn role(
        &self,
        name: &pbps_model::RoleName,
        spelling: pbps_model::operation::Spelling,
    ) -> Result<Uid, pbps_model::operation::OwnerError> {
        self.inner.role(name, spelling)
    }
}

#[test]
fn an_unreadable_baseline_name_reaches_the_catalog_and_replay_refusals_with_its_name() {
    use super::shadow::{Stage, Verdict, judge_slots};
    use pbps_model::operation::{OwnerError, Spelling};
    let plan = Plan::new(&[("t", "app.t")], &[], vec![drop_table("t", "app.t")]);
    let names = PlanNames::of(&plan.logical, &plan.after_ids).unwrap();
    let plan_owners = PlanOwners::new(names, &plan.before_ids, &plan.after_ids);
    let before = Snapshot {
        schema: &plan.before,
        ids: &plan.before_ids,
    };
    let ops = Operations::of_plan(&plan.logical);
    let dialect = Slotted { exact: true };
    let facts = CatalogFacts::default();
    let slots = analyse(ops.as_slice(), &plan_owners, before, &dialect);
    // The control: the same plan over readable names gives both answers.
    assert!(carried(ops.as_slice(), &facts, &plan_owners, before, &dialect).is_ok());
    assert!(
        verify(
            ops.as_slice(),
            &slots,
            &dialect,
            None,
            &plan_owners,
            before,
            Unknowns::Listed
        )
        .is_ok()
    );

    let unreadable = |error: OwnerError| Unreadable {
        inner: &plan_owners,
        table: name("app.t"),
        error,
        reads: std::cell::Cell::new(0),
        only_at: None,
    };
    let broken = OwnerError::Names {
        name: "app.t".into(),
        spelling: Spelling::Base,
        why: "two holders".into(),
    };
    let owners = unreadable(broken.clone());
    assert_eq!(
        carried(ops.as_slice(), &facts, &owners, before, &dialect).err(),
        Some(broken.clone())
    );
    assert_eq!(
        verify(
            ops.as_slice(),
            &slots,
            &dialect,
            None,
            &owners,
            before,
            Unknowns::Listed
        )
        .err(),
        Some(broken.clone())
    );
    let findings = judge_slots(
        ops.as_slice(),
        &owners,
        before,
        &dialect,
        None,
        Stage::Final,
    );
    assert!(findings.fails(), "{findings:?}");
    assert!(
        findings
            .0
            .iter()
            .any(|f| f.line.contains("app.t") && f.verdict == Verdict::Fail),
        "the failing line names the table: {findings:?}"
    );

    // A table the project does not declare is no refusal: it holds no name.
    let undeclared = unreadable(OwnerError::Unmanaged {
        name: "app.t".into(),
        spelling: Spelling::Base,
    });
    assert!(carried(ops.as_slice(), &facts, &undeclared, before, &dialect).is_ok());
    assert!(
        verify(
            ops.as_slice(),
            &slots,
            &dialect,
            None,
            &undeclared,
            before,
            Unknowns::Listed
        )
        .is_ok()
    );
}

#[test]
fn a_non_carrier_with_an_unreadable_key_leaves_catalog_movement_and_collisions_unchanged() {
    use pbps_model::operation::{OwnerError, Spelling};
    use pbps_model::plan_names::At;
    use pbps_model::{DataMode, RowChange};

    let plan = Plan::new(
        &[("a", "s1.a")],
        &[("a", "s2.a"), ("claimant", "s1.a_id_seq")],
        vec![
            Change::Row(RowChange::SetDataMode {
                table: name("s1.a"),
                from: Some(DataMode::Exact),
                to: Some(DataMode::Ensure),
            }),
            rename_table("a", "s1.a", "s2.a"),
            Change::Table(TableChange::CreateTable {
                uid: uid("claimant"),
                name: name("s1.a_id_seq"),
                table: Box::default(),
                beside_default: None,
                moves_at_most: None,
            }),
        ],
    );
    let names = PlanNames::of(&plan.logical, &plan.after_ids).unwrap();
    let plan_owners = PlanOwners::new(names, &plan.before_ids, &plan.after_ids);
    let before = Snapshot {
        schema: &plan.before,
        ids: &plan.before_ids,
    };
    let spelling = Spelling::At(At::Before(0));
    let unreadable = OwnerError::Names {
        name: "s1.a".into(),
        spelling,
        why: "two holders".into(),
    };
    let owners = Unreadable {
        inner: &plan_owners,
        table: name("s1.a"),
        error: unreadable.clone(),
        reads: std::cell::Cell::new(0),
        only_at: Some(spelling),
    };
    let ops = Operations::of_plan(&plan.logical);
    assert_eq!(ops.as_slice()[0].key(&owners), Err(unreadable));
    assert_eq!(owners.reads.replace(0), 1);

    let dialect = Slotted { exact: true };
    let facts = CatalogFacts {
        occupants: vec![occupant("s1.a_id_seq", "s1.a", None)],
        ..Default::default()
    };
    let carried = carried(ops.as_slice(), &facts, &owners, before, &dialect).unwrap();
    let carried_reads = owners.reads.replace(0);
    let [moved] = carried.as_slice() else {
        panic!("expected one carried occupant: {carried:?}")
    };
    assert_eq!(moved.step, 1);
    assert_eq!(moved.lands.as_ref().unwrap().to_string(), "s2.a_id_seq");

    let replay = |operations: &Operations| {
        let slots = analyse(operations.as_slice(), &owners, before, &dialect);
        let (_, unread) = slots.effects_with_unread();
        assert!(unread.unowned.is_empty(), "{:?}", unread.unowned);
        verify(
            operations.as_slice(),
            &slots,
            &dialect,
            Some(&facts),
            &owners,
            before,
            Unknowns::Listed,
        )
        .unwrap()
        .0
    };
    assert!(replay(&ops).is_empty());
    let replay_reads = owners.reads.replace(0);
    let reversed = crate::order::reordered_operations(&ops, &[0, 2, 1]);
    assert_eq!(held(&replay(&reversed)), ["held s1.a_id_seq"]);
    let collision_reads = owners.reads.get();
    assert_eq!(
        (carried_reads, replay_reads, collision_reads),
        (0, 0, 0),
        "carried, replay and collision must skip the non-carrier's key"
    );
}
