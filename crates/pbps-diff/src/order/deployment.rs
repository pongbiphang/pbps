//! What depends on a module a PostgreSQL plan drops, and where the plan
//! accounts for it (#314, ADR-0009 §4, DEC-314.1).
//!
//! Every module change on this engine is a `DROP` and a `CREATE` (ADR-0009 §3),
//! and the engine refuses the `DROP` while anything depends on the module: a
//! view over a view, a check constraint or a column default calling a
//! function, an index using one. `modules::dependents` has enumerated those
//! from `pg_depend` since ADR-0009 §4 was written, and nothing called it — so a
//! saved plan could omit an unchanged dependent and reach an engine-refused
//! `DROP` at apply time, which is the applyable-and-predictably-fails outcome
//! SPEC §7.5 exists to prevent.
//!
//! The planner's half is [`weave`]: every dependent the plan does not already
//! remove before the module's drop is removed there, and every dependent the
//! declarations keep is put back after the module's create, in the plan where
//! the approver sees it. The apply's half is [`unaccounted`], which only asks
//! whether the saved plan still removes everything that depends on what it
//! drops — a dependent created after planning is one the approver never saw,
//! and the plan is refused rather than extended.
//!
//! Pure over the dependents already read, so the ordering is testable without
//! an engine; the reads are `engine::module_dependents`'.

use crate::order::PlanningPlan;
#[cfg(test)]
mod pending_golden_tests;
pub mod schedule;
mod sources;
use sources::{Intent, Projection, View};

use pbps_model::ValueSource;
use pbps_model::part_effects::{DefaultChange, Effect, Origin, Part as DependencyPart, PartEffect};
use pbps_model::physical_sources::{ColumnAt, Located, Owner, PhysicalSources};
use pbps_model::plan_names::{At, PlanNames};

/// Each rebuild of the projection borrows the current immutable order. A
/// splice must release that view; the next lookup then sees the new boundary.
#[derive(Clone, Copy)]
pub struct Sources<'a> {
    pub before: crate::Side<'a>,
    pub after: &'a IdsFile,
}

impl Sources<'_> {
    pub fn project<'p>(
        &'p self,
        changes: &'p [PlannedChange],
    ) -> Result<PhysicalSources<'p>, String> {
        let names = PlanNames::of(changes, self.after).map_err(|e| e.to_string())?;
        PhysicalSources::of(names, self.before.schema, self.before.ids).map_err(|e| e.to_string())
    }
}

// A cache borrows the same immutable slice as the physical-source view.
// Every splice releases both; the next view projects the new steps (DEC-1981.1).
//
// Through the resolver's counted classifier, so a test sees every real call:
// one per step, whatever the number of dependents looked up in the result.
fn projected_parts(changes: &[PlannedChange]) -> Vec<Vec<PartEffect<'_>>> {
    changes
        .iter()
        .map(|p| crate::resolver::part_effects(&p.change))
        .collect()
}

fn boundary(changes: &[PlannedChange], i: usize) -> At {
    if i == changes.len() {
        At::End
    } else {
        At::Before(i)
    }
}

use std::collections::{BTreeMap, BTreeSet};

use super::catalog::{Dependent, Holds, ModuleEdit, Part, graph::ModuleAdapter};
use crate::order::expand::{self, Added, Addition, Anchor, Expansion, Order, Rewrite, expand};
use crate::order::{Schedule, Source};
use pbps_dialect::Dialect;
use pbps_model::ColumnChange;
use pbps_model::ConstraintChange;
use pbps_model::IndexChange;
use pbps_model::ModuleChange;
use pbps_model::PartitionChange;
use pbps_model::RowChange;
use pbps_model::TableChange;
use pbps_model::TablePropertyChange;
use pbps_model::TypeValueChange;
use pbps_model::resolver::OrderReason;
use pbps_model::{
    Change, ChangeSet, ColumnRef, IdsFile, ModuleDeps, ModuleId, ModuleKind, Partitions,
    PlannedChange, Schema, TableName,
};

/// The functions and procedures the plan drops and creates again: an
/// `AlterModule`, or a `DropModule` with a `CreateModule` of the same id.
fn rebuilt_routines(changes: &ChangeSet) -> BTreeSet<ModuleId> {
    let created: BTreeSet<&ModuleId> = changes
        .changes
        .iter()
        .filter_map(|p| {
            let Change::Module(ModuleChange::CreateModule { id, .. }) = &p.change else {
                return None;
            };
            Some(id)
        })
        .collect();
    // Collected once, so that a plan altering many routines does not scan
    // itself once per routine (#3383 review).
    let altered: BTreeSet<&ModuleId> = changes
        .changes
        .iter()
        .filter_map(|p| {
            let Change::Module(ModuleChange::AlterModule { id, .. }) = &p.change else {
                return None;
            };
            Some(id)
        })
        .collect();
    let routine = |kind: ModuleKind| matches!(kind, ModuleKind::Function | ModuleKind::Procedure);
    dropped_modules(changes)
        .into_iter()
        .filter(|(id, kind)| routine(*kind) && (created.contains(id) || altered.contains(id)))
        .map(|(id, _)| id)
        .collect()
}

/// Every module this plan drops, rebuilt or not, in plan order: an
/// `AlterModule` (emitted as a drop and a create in one step) and a
/// `DropModule` (alone, or paired with a `CreateModule` of the same id).
///
/// A plain drop is here too, unlike `engine::rebuilt_modules`: a rebuild is
/// what `before_a_rebuild` is about, but a dependent refuses the `DROP`
/// whether or not a `CREATE` follows it.
// The complement is every change that does not drop a module.
#[allow(clippy::wildcard_enum_match_arm)]
pub fn dropped_modules(changes: &ChangeSet) -> Vec<(ModuleId, ModuleKind)> {
    let mut out: Vec<(ModuleId, ModuleKind)> = Vec::new();
    // The order is the plan's; the set only answers "seen already", which a
    // scan of `out` would answer once per module, quadratically (#3410
    // review: SQL Server collects every module a plan alters).
    let mut seen: BTreeSet<ModuleId> = BTreeSet::new();
    for p in &changes.changes {
        let found = match &p.change {
            Change::Module(ModuleChange::AlterModule { id, module, .. }) => {
                Some((id.clone(), module.kind))
            }
            Change::Module(ModuleChange::DropModule { id, kind }) => Some((id.clone(), *kind)),
            _ => None,
        };
        if let Some(found) = found
            && seen.insert(found.0.clone())
        {
            out.push(found);
        }
    }
    out
}

/// The declared modules among the dependents that this plan does not touch:
/// the ones the plan has to rebuild around the module under them, and has to
/// ask the differ to, so their grants and `PUBLIC` execute are restated with
/// them (`crate::diff_rebuilding`).
#[allow(clippy::wildcard_enum_match_arm)]
pub fn untouched_module_dependents(
    changes: &ChangeSet,
    found: &BTreeMap<ModuleId, Vec<Dependent>>,
    declared: &Schema,
) -> std::collections::BTreeSet<ModuleId> {
    let touched = |x: &ModuleId| {
        changes.changes.iter().any(|p| match &p.change {
            Change::Module(ModuleChange::AlterModule { id, .. })
            | Change::Module(ModuleChange::DropModule { id, .. })
            | Change::Module(ModuleChange::CreateModule { id, .. }) => id == x,
            _ => false,
        })
    };
    // A root the plan drops and never creates again is gone for good. A
    // declared module still depending on it cannot be rebuilt around it: the
    // rebuild would create it against a module that no longer exists, and
    // the plan would fail at apply. Left out here, it reaches `weave`'s
    // refusal of a kept dependent of a module dropped for good, by name
    // (DEC-314.1, #947).
    let recreated = |root: &ModuleId| {
        changes.changes.iter().any(|p| match &p.change {
            Change::Module(ModuleChange::AlterModule { id, .. })
            | Change::Module(ModuleChange::CreateModule { id, .. }) => id == root,
            _ => false,
        })
    };
    // Left out wherever else it is found: a view on a dropped function and
    // on a rebuilt one is still a view on the dropped function, and rebuilding
    // it for the second would hand `weave` a create to take as its
    // restoration from the first.
    //
    // Unless the plan cuts its path to the dropped root. `dependents` is
    // transitive, so a view `v2` over an edited `v1` over `f` is listed under
    // `f` even when the edit makes `v1` stop calling `f`. That `v2` is on `f`
    // only through `v1`, it is listed under `v1` too (a module the plan
    // drops), and it is rebuilt around `v1` as any view over an edited view
    // is (#1069 review). A module listed under both `f` and such a `v1` that
    // also calls `f` directly cannot be told apart without parsing; it is
    // rebuilt, and its `CREATE` fails at apply, which is the loud outcome,
    // where refusing would turn the valid plan away.
    let under = |root: &ModuleId, x: &ModuleId| {
        found.get(root).is_some_and(|deps| {
            deps.iter()
                .any(|d| matches!(&d.holds, Holds::Module(y) if y == x))
        })
    };
    let on_a_dropped_root: std::collections::BTreeSet<&ModuleId> = found
        .iter()
        .filter(|(root, _)| !recreated(root))
        .flat_map(|(root, deps)| {
            deps.iter().filter_map(move |d| match &d.holds {
                Holds::Module(x) => Some((root, x)),
                Holds::TablePart { .. } | Holds::DomainCheck { .. } | Holds::Unrepresentable(_) => {
                    None
                }
            })
        })
        .filter(|(root, x)| {
            !found
                .get(*root)
                .into_iter()
                .flatten()
                .any(|m| match &m.holds {
                    Holds::Module(m) => m != *x && touched(m) && under(m, x),
                    Holds::TablePart { .. }
                    | Holds::DomainCheck { .. }
                    | Holds::Unrepresentable(_) => false,
                })
        })
        .map(|(_, x)| x)
        .collect();
    found
        .values()
        .flatten()
        .filter_map(|d| match &d.holds {
            Holds::Module(x)
                if declared.modules.contains_key(x)
                    && !touched(x)
                    && !on_a_dropped_root.contains(x) =>
            {
                Some(x.clone())
            }
            Holds::Module(_)
            | Holds::TablePart { .. }
            | Holds::DomainCheck { .. }
            | Holds::Unrepresentable(_) => None,
        })
        .collect()
}

/// Where a dropped module leaves the plan and where it comes back.
struct Span {
    drop_at: usize,
    create_at: Option<usize>,
}

#[allow(clippy::wildcard_enum_match_arm)]
fn span(changes: &[PlannedChange], root: &ModuleId) -> Option<Span> {
    let mut drop_at = None;
    let mut create_at = None;
    for (i, p) in changes.iter().enumerate() {
        match &p.change {
            Change::Module(ModuleChange::AlterModule { id, .. }) if id == root => {
                drop_at = Some(i);
                create_at = Some(i);
            }
            Change::Module(ModuleChange::DropModule { id, .. }) if id == root => drop_at = Some(i),
            Change::Module(ModuleChange::CreateModule { id, .. }) if id == root => {
                create_at = Some(i)
            }
            _ => {}
        }
    }
    let drop_at = drop_at?;
    Some(Span {
        drop_at,
        create_at: create_at.filter(|c| *c >= drop_at),
    })
}

/// How the plan changes `root`, read from the change its span starts at: the
/// reasons a woven holder step gives must say what the SQL does, so an
/// approver is not told that a function SQL Server changes in place is
/// dropped (#3410 review). `ModuleEdit::of` keeps the rebuild's wording on
/// PostgreSQL and SQLite.
#[allow(clippy::wildcard_enum_match_arm)]
fn edit_at(changes: &[PlannedChange], at: &Span, dialect: &dyn Dialect) -> ModuleEdit {
    match &changes[at.drop_at].change {
        Change::Module(ModuleChange::AlterModule { module, .. }) => {
            ModuleEdit::of(dialect, module.kind, false)
        }
        Change::Module(ModuleChange::DropModule { kind, .. }) => {
            ModuleEdit::of(dialect, *kind, true)
        }
        _ => ModuleEdit::Rebuilt,
    }
}

// These callers ask different questions of the same part address. Parent
// reach belongs to removal above, never to exact restoration (DEC-1699.1).
#[allow(clippy::wildcard_enum_match_arm)]
fn exact_dependent(part: &DependencyPart<'_>, holds: &Holds) -> bool {
    match (part, holds) {
        (DependencyPart::Module { id, .. }, Holds::Module(module)) => *id == module,
        (
            DependencyPart::DomainCheck { domain, name },
            Holds::DomainCheck {
                domain: target,
                name: target_name,
            },
        ) => *domain == target && *name == target_name.raw(),
        (
            DependencyPart::PrimaryKey(table),
            Holds::TablePart {
                table: target,
                part: Part::PrimaryKey(_),
            },
        ) => *table == target,
        (
            DependencyPart::Named {
                table,
                kind: pbps_model::Part::Unique,
                name,
            },
            Holds::TablePart {
                table: target,
                part: Part::Unique(target_name),
            },
        )
        | (
            DependencyPart::Named {
                table,
                kind: pbps_model::Part::ForeignKey,
                name,
            },
            Holds::TablePart {
                table: target,
                part: Part::ForeignKey(target_name),
            },
        )
        | (
            DependencyPart::Named {
                table,
                kind: pbps_model::Part::Check,
                name,
            },
            Holds::TablePart {
                table: target,
                part: Part::Check(target_name),
            },
        )
        | (
            DependencyPart::Named {
                table,
                kind: pbps_model::Part::Index,
                name,
            },
            Holds::TablePart {
                table: target,
                part: Part::Index(target_name),
            },
        )
        | (
            DependencyPart::Named {
                table,
                kind: pbps_model::Part::Exclusion,
                name,
            },
            Holds::TablePart {
                table: target,
                part: Part::Exclusion(target_name),
            },
        ) => *table == target && *name == target_name.raw(),
        (
            DependencyPart::Named {
                table,
                kind: pbps_model::Part::Policy,
                name,
            },
            Holds::TablePart {
                table: target,
                part: Part::Policy(target_name),
            },
        ) => *table == target && *name == target_name,
        (
            DependencyPart::Default { column, .. },
            Holds::TablePart {
                table,
                part: Part::Default(name),
            },
        )
        | (
            DependencyPart::Generated(column),
            Holds::TablePart {
                table,
                part: Part::Generated(name),
            },
        ) => column.table == *table && column.name == *name,
        _ => false,
    }
}

/// Whether `change` removes exactly this dependent.
#[allow(clippy::wildcard_enum_match_arm)]
fn removes(parts: &[PartEffect<'_>], holds: &Holds, partitions: &Partitions) -> bool {
    parts.iter().any(|fact| {
        if fact.effect != Effect::Removed
            && !matches!(
                (&fact.part, fact.effect),
                (DependencyPart::Generated(_), Effect::Rewritten)
            )
        {
            return false;
        }
        match (&fact.part, holds) {
            (
                DependencyPart::Default { column, change },
                Holds::TablePart {
                    table,
                    part: Part::Default(name),
                },
            ) => {
                column.name == *name
                    && match change {
                        DefaultChange::Partition { .. } => column.table == *table,
                        DefaultChange::Column { .. } | DefaultChange::Declaration => {
                            reaches(&column.table, table, partitions)
                        }
                    }
            }
            (
                DependencyPart::Generated(column),
                Holds::TablePart {
                    table,
                    part: Part::Generated(name),
                },
            ) => column.name == *name && reaches(&column.table, table, partitions),
            _ => exact_dependent(&fact.part, holds),
        }
    })
}

/// Whether `change` creates exactly this dependent.
///
/// Exact, unlike [`removes`]: a parent's `SET DEFAULT` gives each partition
/// the parent's default, and a partition's own comes back only through its
/// own change, which has to be the one placed after the module (#1699).
#[allow(clippy::wildcard_enum_match_arm)]
fn restores(parts: &[PartEffect<'_>], holds: &Holds, _: &Partitions) -> bool {
    parts.iter().any(|fact| {
        fact.origin == Origin::Direct
            && fact.effect == Effect::Created
            && !matches!(fact.part, DependencyPart::Generated(_))
            && exact_dependent(&fact.part, holds)
    })
}

/// Whether `change` takes the dependent away with something larger: its
/// table, or the column a default belongs to. The plan still needs the exact
/// removal before the module's drop, but a dependent it takes away this way
/// is one the declarations let go of, not one they fail to hold.
#[allow(clippy::wildcard_enum_match_arm)]
fn removes_with_its_owner(
    parts: &[PartEffect<'_>],
    holds: &Holds,
    partitions: &Partitions,
) -> bool {
    parts
        .iter()
        .any(|fact| match (&fact.part, fact.effect, holds) {
            (DependencyPart::Table(name), Effect::Removed, Holds::TablePart { table, .. }) => {
                *name == table
            }
            (
                DependencyPart::Column(column),
                Effect::Removed,
                Holds::TablePart {
                    table,
                    part: Part::Default(name) | Part::Generated(name),
                },
            ) => column.name == *name && reaches(&column.table, table, partitions),
            _ => false,
        })
}

/// The partitions of `schema` that stand through the whole plan: every one
/// but those it attaches, detaches or drops. The declarations at plan time
/// and the baseline read at apply then give the same relation, and a
/// parent's change is taken to reach only a partition it reaches wherever it
/// runs (DEC-1699.1).
#[allow(clippy::wildcard_enum_match_arm)]
pub fn standing_partitions(schema: &Schema, cs: &ChangeSet) -> Partitions {
    let moving: Vec<&TableName> = cs
        .changes
        .iter()
        .filter_map(|p| match &p.change {
            Change::Partition(PartitionChange::AttachPartition { table, .. })
            | Change::Partition(PartitionChange::DetachPartition { table, .. }) => Some(table),
            Change::Table(TableChange::DropTable {
                name,
                detach_from: Some(_),
                ..
            }) => Some(name),
            _ => None,
        })
        .collect();
    Partitions::of(schema).without(moving)
}

/// Whether a change to a column of `changed` reaches a part of `table`: the
/// table itself, or the parent of a partition, whose column changes the
/// engine recurses into every partition. A partition's part names the
/// partition, and the parent's change names the parent alone (DEC-1699.1).
fn reaches(changed: &TableName, table: &TableName, partitions: &Partitions) -> bool {
    changed == table || partitions.parent(table) == Some(changed)
}

/// Whether `change` edits this dependent in one step that drops and creates
/// it: a view's `AlterModule`, or a default changed from one expression to
/// another.
#[allow(clippy::wildcard_enum_match_arm)]
fn edits_in_place(parts: &[PartEffect<'_>], holds: &Holds, _: &Partitions) -> bool {
    parts.iter().any(|fact| {
        fact.effect == Effect::Rewritten
            && matches!(
                fact.part,
                DependencyPart::Module { .. } | DependencyPart::Default { .. }
            )
            && exact_dependent(&fact.part, holds)
    })
}

/// The removal and the restoration one change that edits a dependent in place
/// is made of, so each half can be put on its own side of the module: a
/// view's `AlterModule` is one step that drops and creates, and a default
/// changed from one expression to another is one statement.
#[allow(clippy::wildcard_enum_match_arm)]
fn in_place_parts(change: &Change) -> Option<(Change, Change)> {
    Some(match change.clone() {
        Change::Module(ModuleChange::AlterModule { id, module, .. }) => (
            Change::Module(ModuleChange::DropModule {
                id: id.clone(),
                kind: module.kind,
            }),
            Change::Module(ModuleChange::CreateModule { id, module }),
        ),
        Change::Column(ColumnChange::AlterColumnDefault {
            uid,
            column,
            from,
            to,
        }) => (
            Change::Column(ColumnChange::AlterColumnDefault {
                uid: uid.clone(),
                column: column.clone(),
                from,
                to: None,
            }),
            Change::Column(ColumnChange::AlterColumnDefault {
                uid,
                column,
                from: None,
                to,
            }),
        ),
        Change::Partition(PartitionChange::SetPartitionDefault {
            uid,
            table,
            parent,
            column,
            from,
            to,
            fallback,
        }) => (
            Change::Partition(PartitionChange::SetPartitionDefault {
                uid: uid.clone(),
                table: table.clone(),
                parent: parent.clone(),
                column: column.clone(),
                from,
                to: None,
                fallback: None,
            }),
            Change::Partition(PartitionChange::SetPartitionDefault {
                uid,
                table,
                parent,
                column,
                from: None,
                to,
                fallback,
            }),
        ),
        _ => return None,
    })
}

fn planned(change: Change, dialect: &dyn Dialect) -> PlannedChange {
    let mut p = PlannedChange::new(change);
    p.risks = dialect.change_risks(&p.change);
    p
}

/// The dependent as the plan names it just before change `i`.
///
/// The catalog names it as the database does now, and a plan that renames its
/// table or column says the new name from the rename on: the differ sorts
/// renames after a `DropModule` and before an `AlterModule`, so one dependent
/// has two names in one plan, and each change must be matched, and each
/// synthesized one written, with the name that holds at its own position.
fn named_at(
    sources: &(impl View + ?Sized),
    at: At,
    holds: &Holds,
    intent: Intent,
) -> Option<Holds> {
    let (table, part) = match holds {
        // A domain renamed by this plan is named as it is at `at`, through
        // its uid (#3383 review); one the plan does not track keeps the
        // catalog's name. Unreadable type history proves neither, so the
        // step is not placed by spelling (#3383 review).
        Holds::DomainCheck { domain, name } => {
            let names = sources.names();
            let here = match names.type_holder(domain, At::Start) {
                Ok(pbps_model::plan_names::Holder::Tracked(uid)) => names.type_at(uid, at)?.clone(),
                Ok(
                    pbps_model::plan_names::Holder::Unmanaged
                    | pbps_model::plan_names::Holder::Vacant,
                ) => domain.clone(),
                Err(_) => return None,
            };
            return Some(Holds::DomainCheck {
                domain: here,
                name: name.clone(),
            });
        }
        Holds::TablePart { table, part } => (table, part),
        Holds::Module(_) | Holds::Unrepresentable(_) => return Some(holds.clone()),
    };
    let (table, part) = match part {
        Part::Default(column) | Part::Generated(column) => {
            let Located::Present(here) = sources.column_template(&table.column(column), at, intent)
            else {
                return None;
            };
            let part = match part {
                Part::Default(_) => Part::Default(here.address.name),
                Part::Generated(_) => Part::Generated(here.address.name),
                Part::PrimaryKey(_)
                | Part::Unique(_)
                | Part::ForeignKey(_)
                | Part::Check(_)
                | Part::Index(_)
                | Part::Exclusion(_)
                | Part::Policy(_) => unreachable!(),
            };
            (here.address.table, part)
        }
        Part::PrimaryKey(_)
        | Part::Unique(_)
        | Part::ForeignKey(_)
        | Part::Check(_)
        | Part::Index(_)
        | Part::Exclusion(_)
        | Part::Policy(_) => {
            let Located::Present(table) = sources.table_template(table, at, intent) else {
                return None;
            };
            (table, part.clone())
        }
    };
    Some(Holds::TablePart { table, part })
}

/// Checks and indexes have no column owner to select. Their payload stays
/// declared while their table follows the physical source at insertion.
#[allow(clippy::wildcard_enum_match_arm)]
fn respell(p: &mut PlannedChange, holds: &Holds, dialect: &dyn Dialect) {
    if let (
        Holds::DomainCheck { domain, .. },
        Change::TypeValue(pbps_model::TypeValueChange::AlterDomain { name, .. }),
    ) = (holds, &mut p.change)
    {
        // The declaration's name for the payload, the one the domain has
        // where the step runs for the statement (#3383 review).
        *name = domain.clone();
        return;
    }
    let Holds::TablePart { table, .. } = holds else {
        return;
    };
    match &mut p.change {
        Change::Constraint(ConstraintChange::SetPrimaryKey { table: t, .. })
        | Change::Constraint(ConstraintChange::DropUnique { table: t, .. })
        | Change::Constraint(ConstraintChange::AddUnique { table: t, .. })
        | Change::Constraint(ConstraintChange::DropForeignKey { table: t, .. })
        | Change::Constraint(ConstraintChange::AddForeignKey { table: t, .. })
        | Change::Constraint(ConstraintChange::DropCheck { table: t, .. })
        | Change::Constraint(ConstraintChange::AddCheck { table: t, .. })
        | Change::Index(IndexChange::DropIndex { table: t, .. })
        | Change::Index(IndexChange::AddIndex { table: t, .. })
        | Change::Constraint(ConstraintChange::SetExclusion { table: t, .. }) => *t = table.clone(),
        _ => return,
    }
    p.risks = dialect.change_risks(&p.change);
}

#[allow(clippy::wildcard_enum_match_arm)]
fn respell_at(
    p: &mut PlannedChange,
    original: &Holds,
    sources: &(impl View + ?Sized),
    at: At,
    intent: Intent,
    dialect: &dyn Dialect,
) -> Result<(), String> {
    let here = named_at(sources, at, original, intent).ok_or_else(|| {
        "the dependent's physical source is unavailable at its insertion boundary".to_owned()
    })?;
    let Holds::TablePart {
        table,
        part: Part::Default(column),
    } = original
    else {
        respell(p, &here, dialect);
        if let Change::Constraint(ConstraintChange::AddForeignKey { constraint, .. }) =
            &mut p.change
        {
            let names = sources.names();
            let target = match names.holder(&constraint.references_table, At::End) {
                pbps_model::plan_names::Holder::Tracked(uid) => names.table_at(uid, at),
                pbps_model::plan_names::Holder::Unmanaged
                | pbps_model::plan_names::Holder::Vacant => None,
            };
            let Some(target) = target else {
                return Err(
                    "the foreign key target is unavailable at its restoration boundary".into(),
                );
            };
            constraint.references_table = target.clone();
            p.risks = dialect.change_risks(&p.change);
        }
        return Ok(());
    };
    let Located::Present(located) = sources.column_template(&table.column(column), at, intent)
    else {
        return Err("the default's physical source is unavailable".into());
    };
    let (from, to, fallback, origin) = match &p.change {
        Change::Column(ColumnChange::AlterColumnDefault { uid, from, to, .. }) => {
            // A standing parent's change still recurses into its child. It
            // keeps its identity, but uses its name at the new boundary.
            if let Owner::Partition { parent } = &located.owner
                && let Some((table_uid, name)) = sources.names().column_at(uid, at)
                && let Some(table) = sources.names().table_at(table_uid, at)
                && table == parent
            {
                p.change = Change::Column(ColumnChange::AlterColumnDefault {
                    uid: uid.clone(),
                    column: table.column(name),
                    from: from.clone(),
                    to: to.clone(),
                });
                p.risks = dialect.change_risks(&p.change);
                return Ok(());
            }
            (from.clone(), to.clone(), None, None)
        }
        Change::Partition(PartitionChange::SetPartitionDefault {
            from,
            to,
            fallback,
            parent,
            ..
        }) => (
            from.clone(),
            to.clone(),
            fallback.clone(),
            Some(parent.clone()),
        ),
        _ => return Ok(()),
    };
    p.change = default_change(Some(located), from, to, fallback, origin)?;
    p.risks = dialect.change_risks(&p.change);
    Ok(())
}

/// Synthesis and movement share the boundary's typed ownership. A desired
/// name cannot identify an earlier holder, especially across attach/detach.
fn default_change(
    located: Option<ColumnAt>,
    from: Option<String>,
    to: Option<String>,
    fallback: Option<String>,
    origin: Option<TableName>,
) -> Result<Change, String> {
    let located =
        located.ok_or("the default's physical source is unavailable at its insertion boundary")?;
    let (column_uid, parent) = match located.owner {
        Owner::Column(uid) => (Some(uid), None),
        Owner::Partition { parent } => (None, Some(parent)),
        Owner::Unavailable => {
            return Err(
                "the default's managed owner is unavailable at its insertion boundary".into(),
            );
        }
    };
    // Ownership and expression origin are different facts. An inherited
    // default needs the parent's write path even before ATTACH; the existing
    // table-keyed change carries that origin without inventing a column UID
    // or losing it in an ordinary column's `to` expression (DEC-1875.1).
    let inherited = to.is_none() && fallback.is_some();
    if !inherited && let Some(uid) = column_uid {
        Ok(Change::Column(ColumnChange::AlterColumnDefault {
            uid,
            column: located.address,
            from,
            to,
        }))
    } else {
        Ok(Change::Partition(PartitionChange::SetPartitionDefault {
            uid: located.table_uid,
            table: located.address.table,
            parent: origin
                .or(parent)
                .ok_or("the default's expression origin is unavailable")?,
            column: located.address.name,
            from,
            to,
            fallback,
        }))
    }
}

// Intent belongs to the predicate: a future lookup cannot accidentally match
// a release against another identity's restoration spelling.
#[derive(Clone, Copy)]
struct Probe {
    intent: Intent,
    test: fn(&[PartEffect<'_>], &Holds, &Partitions) -> bool,
}
const REMOVES: Probe = Probe {
    intent: Intent::Release,
    test: removes,
};
const REMOVES_WITH_OWNER: Probe = Probe {
    intent: Intent::Release,
    test: removes_with_its_owner,
};
const RESTORES: Probe = Probe {
    intent: Intent::Restore,
    test: restores,
};
const EDITS: Probe = Probe {
    intent: Intent::Either,
    test: edits_in_place,
};

/// The first change matching `test` against the dependent's name at that
/// change's own position.
fn find(
    sources: &(impl View + ?Sized),
    parts: &[Vec<PartEffect<'_>>],
    holds: &Holds,
    partitions: &Partitions,
    probe: Probe,
) -> Option<usize> {
    let Probe { intent, test } = probe;
    assert_eq!(parts.len(), sources.names().changes().len());
    for (i, facts) in parts.iter().enumerate() {
        let phases: &[Intent] = if sources.pending_for(holds) && intent == Intent::Either {
            &[Intent::Release, Intent::Restore]
        } else {
            std::slice::from_ref(&intent)
        };
        for &phase in phases {
            let parts_at = sources.partitions(partitions, At::Before(i), phase, holds);
            if named_at(sources, At::Before(i), holds, phase)
                .is_some_and(|here| test(facts, &here, &parts_at))
            {
                return Some(i);
            }
        }
    }
    None
}

/// A retired source is never the declarations' next holder of the same name.
fn as_declared(sources: &(impl View + ?Sized), d: &Dependent) -> Option<Dependent> {
    Some(Dependent {
        described: d.described.clone(),
        holds: named_at(sources, At::End, &d.holds, Intent::Restore)?,
    })
}

/// The partition `table` is, as declared.
fn partition_of<'a>(
    declared: &'a Schema,
    table: &TableName,
) -> Option<&'a pbps_model::PartitionOf> {
    declared.tables.get(table)?.partition_of.as_ref()
}

/// The declared default of the column a partition's `column` is, on its
/// parent: what the engine copies into the partition and what it takes back
/// without one of its own.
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

/// The two halves that take a domain's check off around a module and put it
/// back (#2563 slice 3): loosening from the declared domain to the domain
/// without the check, and tightening back. Tightening adds the check
/// `NOT VALID`, vets it and validates it (DEC-1635.8), so the rows the changed
/// routine judges are checked again. Only a declared domain that declares the
/// check reaches here (`Dependent::managed`).
fn domain_check_halves(
    d: &Dependent,
    declared: &Schema,
    ids: &IdsFile,
    domain: &pbps_model::TypeRef,
    name: &pbps_model::ObjectLocalName,
) -> Result<(Change, Change), String> {
    let unsupported = || {
        format!(
            "{}: the declarations hold it, but not in a form pbps can restore",
            pbps_model::escape::Escaped(&d.described)
        )
    };
    let full = declared.types.get(domain).ok_or_else(unsupported)?;
    let mut less = full.clone();
    let pbps_model::ManagedType::Domain { checks, .. } = &mut less else {
        return Err(unsupported());
    };
    checks.remove(name).ok_or_else(unsupported)?;
    let uid = ids
        .types
        .iter()
        .find_map(|(uid, at)| (at == domain).then(|| uid.clone()))
        .ok_or_else(unsupported)?;
    let half = |from: &pbps_model::ManagedType, to: &pbps_model::ManagedType, half| {
        Change::TypeValue(pbps_model::TypeValueChange::AlterDomain {
            uid: uid.clone(),
            name: domain.clone(),
            from: Box::new(from.clone()),
            to: Box::new(to.clone()),
            half,
        })
    };
    Ok((
        half(full, &less, pbps_model::DomainHalf::Loosen),
        half(&less, full, pbps_model::DomainHalf::Tighten),
    ))
}

/// The change that removes a dependent the plan does not remove yet.
pub(super) fn removal_of(
    d: &Dependent,
    declared: &Schema,
    ids: &IdsFile,
    located: Option<ColumnAt>,
) -> Result<Change, String> {
    match &d.holds {
        Holds::Module(x) => {
            // Only a declared module reaches here: an undeclared one the plan
            // does not remove was refused above, and one it does remove is
            // moved rather than synthesized.
            let kind = declared.modules.get(x).map(|m| m.kind).ok_or_else(|| {
                format!(
                    "{}: its kind is not declared",
                    pbps_model::escape::Escaped(&d.described)
                )
            })?;
            Ok(Change::Module(ModuleChange::DropModule {
                id: x.clone(),
                kind,
            }))
        }
        Holds::DomainCheck { domain, name } => {
            domain_check_halves(d, declared, ids, domain, name).map(|(loosen, _)| loosen)
        }
        Holds::TablePart { table, part } => Ok(match part {
            Part::PrimaryKey(from) => Change::Constraint(ConstraintChange::SetPrimaryKey {
                table: table.clone(),
                from: Some(from.clone()),
                to: None,
                nonclustered: false,
            }),
            Part::Unique(name) => Change::Constraint(ConstraintChange::DropUnique {
                table: table.clone(),
                name: name.clone(),
            }),
            Part::ForeignKey(name) => Change::Constraint(ConstraintChange::DropForeignKey {
                table: table.clone(),
                name: name.clone(),
            }),
            Part::Check(name) => Change::Constraint(ConstraintChange::DropCheck {
                table: table.clone(),
                name: name.clone(),
            }),
            Part::Index(name) => Change::Index(IndexChange::DropIndex {
                table: table.clone(),
                name: name.clone(),
            }),
            // `ALTER TABLE .. DROP CONSTRAINT`: the backing index goes with it, and
            // `DROP INDEX` of it is refused (DEC-2448.5). The declaration is the
            // definition the plan restores, and equals the one standing, because a
            // differing one is already a replacement the plan states itself.
            Part::Exclusion(name) => {
                let held = declared
                    .tables
                    .get(table)
                    .and_then(|t| t.exclude.get(name))
                    .ok_or_else(|| {
                        format!(
                            "{}: the declarations do not hold it, so a rebuild could not put it back",
                            pbps_model::escape::Escaped(&d.described)
                        )
                    })?;
                Change::Constraint(ConstraintChange::SetExclusion {
                    table: table.clone(),
                    name: name.clone(),
                    from: Some(Box::new(held.clone())),
                    to: None,
                    rehearsal: None,
                })
            }
            Part::Default(column) => {
                let from = if let Some(of) = partition_of(declared, table) {
                    of.columns.get(column).and_then(|own| own.default.clone())
                } else {
                    declared
                        .tables
                        .get(table)
                        .and_then(|t| t.columns.get(column))
                        .and_then(|c| match &c.value_source {
                            ValueSource::Default(default) => Some(default.clone()),
                            ValueSource::None
                            | ValueSource::Identity(_)
                            | ValueSource::Sequence(_)
                            | ValueSource::Generated(_) => None,
                        })
                };
                default_change(located, from, None, None, None)?
            }
            // No statement takes a generation expression off; only the
            // plan's own expression change can, and `weave` looks for that.
            Part::Policy(_) => {
                return Err(format!(
                    "{}: explicitly remove or replace the dependent policy in the declarations",
                    pbps_model::escape::Escaped(&d.described)
                ));
            }
            Part::Generated(_) => {
                return Err(format!(
                    "{}: a generated column's expression cannot be taken off around the module",
                    pbps_model::escape::Escaped(&d.described)
                ));
            }
        }),
        Holds::Unrepresentable(why) => Err(format!(
            "{} — {why}",
            pbps_model::escape::Escaped(&d.described)
        )),
    }
}

/// The change that puts a declared dependent back.
pub(super) fn restoration_of(
    d: &Dependent,
    declared: &Schema,
    ids: &IdsFile,
    located: Option<ColumnAt>,
) -> Result<Change, String> {
    let unsupported = || {
        format!(
            "{}: the declarations hold it, but not in a form pbps can restore",
            pbps_model::escape::Escaped(&d.described)
        )
    };
    match &d.holds {
        Holds::Module(x) => {
            let module = declared.modules.get(x).ok_or_else(unsupported)?;
            Ok(Change::Module(ModuleChange::CreateModule {
                id: x.clone(),
                module: Box::new(module.clone()),
            }))
        }
        Holds::DomainCheck { domain, name } => {
            domain_check_halves(d, declared, ids, domain, name).map(|(_, tighten)| tighten)
        }
        Holds::TablePart { table, part } => {
            let t = declared.tables.get(table).ok_or_else(unsupported)?;
            Ok(match part {
                Part::PrimaryKey(_) => Change::Constraint(ConstraintChange::SetPrimaryKey {
                    table: table.clone(),
                    from: None,
                    to: Some(t.primary_key.as_ref().ok_or_else(unsupported)?.clone()),
                    nonclustered: !t.primary_key_is_clustered(),
                }),
                Part::Unique(name) => Change::Constraint(ConstraintChange::AddUnique {
                    table: table.clone(),
                    name: name.clone(),
                    constraint: t.unique.get(name).ok_or_else(unsupported)?.clone(),
                    clustered: t.unique_is_clustered(name.raw()),
                }),
                Part::ForeignKey(name) => Change::Constraint(ConstraintChange::AddForeignKey {
                    table: table.clone(),
                    name: name.clone(),
                    constraint: Box::new(t.foreign_keys.get(name).ok_or_else(unsupported)?.clone()),
                }),
                Part::Check(name) => Change::Constraint(ConstraintChange::AddCheck {
                    table: table.clone(),
                    name: name.clone(),
                    constraint: t.checks.get(name).ok_or_else(unsupported)?.clone(),
                }),
                Part::Index(name) => Change::Index(IndexChange::AddIndex {
                    table: table.clone(),
                    name: name.clone(),
                    index: Box::new(t.indexes.get(name).ok_or_else(unsupported)?.clone()),
                    clustered: false,
                    rehearsal: None,
                }),
                Part::Exclusion(name) => Change::Constraint(ConstraintChange::SetExclusion {
                    table: table.clone(),
                    name: name.clone(),
                    from: None,
                    to: Some(Box::new(
                        t.exclude.get(name).ok_or_else(unsupported)?.clone(),
                    )),
                    rehearsal: None,
                }),
                Part::Policy(_) | Part::Generated(_) => return Err(unsupported()),
                Part::Default(column) => {
                    let (to, fallback, origin) = if let Some(of) = &t.partition_of {
                        (
                            of.columns.get(column).and_then(|own| own.default.clone()),
                            parent_default(declared, table, column.raw()),
                            Some(of.parent.clone()),
                        )
                    } else {
                        let to = match &t.columns.get(column).ok_or_else(unsupported)?.value_source
                        {
                            ValueSource::Default(default) => Some(default.clone()),
                            ValueSource::None
                            | ValueSource::Identity(_)
                            | ValueSource::Sequence(_)
                            | ValueSource::Generated(_) => None,
                        };
                        (to, None, None)
                    };
                    if to.is_none() && fallback.is_none() {
                        return Err(unsupported());
                    }
                    default_change(located, None, to, fallback, origin)?
                }
            })
        }
        Holds::Unrepresentable(_) => Err(unsupported()),
    }
}

/// Only defaults need a column owner when synthesizing a table part. A
/// missing source remains an error in `default_change`, never a new holder.
pub(super) fn default_location(
    sources: &PhysicalSources<'_>,
    original: &Holds,
    at: At,
) -> Option<ColumnAt> {
    template_location(sources, original, at, Intent::Restore)
}

fn template_location(
    sources: &(impl View + ?Sized),
    original: &Holds,
    at: At,
    intent: Intent,
) -> Option<ColumnAt> {
    let Holds::TablePart {
        table,
        part: Part::Default(column),
    } = original
    else {
        return None;
    };
    match sources.column_template(&table.column(column), at, intent) {
        Located::Present(here) => Some(here),
        Located::Retired | Located::Unavailable => None,
    }
}

/// A check a table this plan attaches holds as its parent's. The parent's
/// own, which the declarations hold and which depends on the same module, is
/// removed and restored around the rebuild, and both reach the partition as
/// they recurse, so this one is never put back. Measured on 16 and 18, once
/// attached it is the parent's inherited copy, which the engine refuses to
/// drop on its own and the parent's drop takes with it; only before the
/// attach is it the table's to remove (#1642 review).
fn its_parents_once_attached(changes: &[PlannedChange], holds: &Holds) -> bool {
    attached_at(changes, holds).is_some()
}

/// Whether a check of a table this plan attaches goes with its parent's
/// before `drop_at`: attached first, and the parent's check of its name
/// dropped after the attach and before `drop_at`.
fn taken_by_its_parent(changes: &[PlannedChange], holds: &Holds, drop_at: usize) -> bool {
    let (
        Some(attach),
        Holds::TablePart {
            part: Part::Check(name),
            ..
        },
    ) = (attached_at(changes, holds), holds)
    else {
        return false;
    };
    // Attached after the drop, the copy is still the table's own when the
    // module goes, and nothing of the parent's takes it.
    if attach >= drop_at {
        return false;
    }
    let Change::Partition(PartitionChange::AttachPartition { parent, .. }) =
        &changes[attach].change
    else {
        return false;
    };
    changes[attach..drop_at].iter().any(|p| {
        matches!(&p.change, Change::Constraint(ConstraintChange::DropCheck { table, name: n }) if table == parent && n == name)
    })
}

/// Where this plan attaches the table holding `holds`, a check its
/// partition declaration does not keep as its own. One it keeps stays the
/// table's across the attach, is no copy of the parent's, and is woven around
/// the rebuild as any declared check (#1642 review).
fn attached_at(changes: &[PlannedChange], holds: &Holds) -> Option<usize> {
    let Holds::TablePart {
        table,
        part: Part::Check(name),
    } = holds
    else {
        return None;
    };
    changes.iter().position(|p| {
        matches!(&p.change, Change::Partition(PartitionChange::AttachPartition { table: t, shape, .. })
            if t == table && !shape.checks.contains_key(name))
    })
}

/// Puts every dependent of every module this plan drops on the right side of
/// that drop: removed before it, and — when the declarations keep it —
/// restored after the module's create. Returns how many changes it added.
///
/// A change the plan already has is moved rather than duplicated: a view the
/// declarations drop is dropped before the function under it, not after; a
/// view the declarations edit is split into its drop and its create, one on
/// each side. What the plan does not have is synthesized from the
/// declarations, which is the only place pbps can put an object back from.
///
/// Refused, with every name, when a dependent cannot be accounted for: one
/// the model cannot represent, one this project does not declare and the plan
/// does not remove, and one the declarations keep on a module this plan
/// drops for good (`DROP … CASCADE` is not offered, SPEC 14.3).
///
/// `found` is each dropped module's dependents in `modules::dependents`'
/// order, deepest first; the removals go in that order and the restorations
/// in its reverse, which is DECISIONS 311's topological order.
///
/// The refusals come first. The steps are added by the rule driver, one
/// obligation at a time, with [`Weave`] as its expansion: nothing here moves
/// a change itself, `settle` does, over the edges each rewrite states
/// (DEC-1958.2).
pub fn weave(
    cs: &mut PlanningPlan,
    found: &BTreeMap<ModuleId, Vec<Dependent>>,
    declared: &Schema,
    sources: Sources<'_>,
    dialect: &dyn Dialect,
    skips: &BTreeMap<ModuleId, String>,
) -> Result<usize, String> {
    let roots = dropped_modules(cs);
    let mut refused: Vec<String> = Vec::new();
    let partitions = standing_partitions(declared, cs);
    let view = Projection::of(
        &sources,
        &cs.changes,
        declared,
        found.values().flatten(),
        &cs.boundaries.parents(),
    )?;
    let parts = projected_parts(&cs.changes);
    // Read once: SQL Server's catalog gives every root an entry, holders or
    // not, so a lookup per root would scan the plan once per changed function.
    let dropped: BTreeSet<&ModuleId> = cs
        .changes
        .iter()
        .filter_map(|p| {
            if let Change::Module(ModuleChange::DropModule { id, .. }) = &p.change {
                Some(id)
            } else {
                None
            }
        })
        .collect();
    for (root, kind) in &roots {
        let Some(deps) = found.get(root) else {
            continue;
        };
        let blocked: Vec<Dependent> = deps
            .iter()
            .filter(|d| {
                let accounted = find(&view, &parts, &d.holds, &partitions, REMOVES).is_some()
                    || find(&view, &parts, &d.holds, &partitions, REMOVES_WITH_OWNER).is_some();
                matches!(d.holds, Holds::Unrepresentable(_))
                    || (!as_declared(&view, d).is_some_and(|d| d.managed(declared))
                        && !accounted
                        && !its_parents_once_attached(&cs.changes, &d.holds))
            })
            .cloned()
            .collect();
        if let Some(why) = super::catalog::unmanaged_refusal_for(
            root,
            &blocked,
            &Schema::default(),
            ModuleEdit::of(dialect, *kind, dropped.contains(root)),
        ) {
            refused.push(why);
        }
    }
    // A partition's copy of its parent's check or index is the parent's to
    // the dependents query (#1745 review). The parent's drop, placed before
    // the module's, takes every copy while the partitions are attached, and
    // its add after the module's create puts them back. A detach between the
    // two finds no copy to give the declared name, and would leave the
    // detached table without it. Two plans, as for the parent's own changes
    // (DEC-1687.1, DEC-1689.1). A table attached is its own until the attach
    // and its parent's after (`its_parents_once_attached`), and one dropped
    // goes with its copy.
    for (root, _) in &roots {
        let Some(deps) = found.get(root) else {
            continue;
        };
        for d in deps {
            let Holds::TablePart {
                table,
                part: Part::Check(_) | Part::Index(_),
            } = &d.holds
            else {
                continue;
            };
            let moving: Vec<String> = cs
                .changes
                .iter()
                .filter_map(|p| {
                    if let Change::Partition(PartitionChange::DetachPartition {
                        table: t,
                        parent,
                        ..
                    }) = &p.change
                        && parent == table
                    {
                        Some(t.shown().to_string())
                    } else {
                        None
                    }
                })
                .collect();
            if !moving.is_empty() {
                refused.push(format!(
                    "`{root}` is rebuilt while this plan detaches {} from {table}, whose {} \
                     calls it; rebuild it and detach in separate plans",
                    moving.join(", "),
                    pbps_model::escape::Escaped(&d.described),
                    table = table.shown(),
                    root = root.shown()
                ));
            }
        }
    }
    // A domain the plan renames while one of its checks is taken off and put
    // back around a rebuilt routine: the rename's statement would carry a
    // definition of the domain that is not the one standing between the two
    // halves, and apply's vet would refuse it. One replay of the domain per
    // step lifts this (#3390); until then, two plans (#3383 review).
    for (root, _) in &roots {
        let Some(deps) = found.get(root) else {
            continue;
        };
        for d in deps {
            let Holds::DomainCheck { domain, name } = &d.holds else {
                continue;
            };
            let renamed = cs.changes.iter().any(|p| {
                matches!(
                    &p.change,
                    Change::Type(pbps_model::TypeChange::RenameType { from, .. }) if from == domain
                )
            });
            // Only a check the declarations keep is put back; one they drop
            // needs no halves, and its rename is the differ's alone.
            if renamed && as_declared(&view, d).is_some_and(|d| d.managed(declared)) {
                refused.push(format!(
                    "`{root}` is rebuilt while this plan renames domain {domain}, whose check \
                     `{check}` calls it; rename the domain and rebuild in separate plans (#3390)",
                    root = root.shown(),
                    domain = domain.shown(),
                    check = name.shown(),
                ));
            }
        }
    }
    if !refused.is_empty() {
        return Err(refused.join("\n\n"));
    }

    let before = cs.changes.len();
    let weave = Weave {
        roots: roots.iter().map(|(root, _)| root.clone()).collect(),
        found: ModuleAdapter::new(found),
        declared,
        sources,
        dialect,
        partitions,
        parents: cs.boundaries.parents(),
        skips,
        rebuilt_routines: rebuilt_routines(cs),
    };
    let given = crate::order::take(cs);

    let done = expand(given, &weave, expand::FACTOR);

    *cs = done?.changes;
    let added = cs.changes.len() - before;
    // A rebuild woven in here carries the index's declared parameters in its
    // `CREATE`, as the differ's own do (#1483 review). The parameter change
    // it subsumes is removed after the driver, which cannot remove a logical
    // change (DEC-1958.4).
    crate::order::normalize(cs);
    // Definitions only: no step moves, appears or changes its identity.
    chain_domain_put_backs(&mut cs.payload.changes);
    weave.seal_rebuilt(&mut cs.payload.changes);
    Ok(added)
}

/// Chains the halves that take checks off one domain and put them back
/// (#2563 slice 3, #3383 review). Each half is built from the declaration
/// alone, as if it were the only one, but two checks of one domain over the
/// same rebuilt routine are two removals in a row: the second starts where
/// the first left the domain. Apply vets each half's definition against the
/// live domain, and the saved plan replays them in order, so each is rewritten
/// to start from the domain as the halves before it left it, keeping only its
/// own delta: the checks it drops, or the checks it adds back.
fn chain_domain_put_backs(changes: &mut [PlannedChange]) {
    let mut current: BTreeMap<pbps_model::Uid, pbps_model::ManagedType> = BTreeMap::new();
    for p in changes {
        // Only the weave's own halves: a domain alteration the declaration
        // asks for is the differ's, and starts from the before-definition.
        if p.provenance.as_ref().map(|o| o.rule) != Some("weave") {
            continue;
        }
        let Change::TypeValue(pbps_model::TypeValueChange::AlterDomain { uid, from, to, .. }) =
            &mut p.change
        else {
            continue;
        };
        let (
            pbps_model::ManagedType::Domain { checks: gone, .. },
            pbps_model::ManagedType::Domain { checks: kept, .. },
        ) = (from.as_ref(), to.as_ref())
        else {
            continue;
        };
        let start = current
            .entry(uid.clone())
            .or_insert_with(|| (**from).clone())
            .clone();
        let mut next = start.clone();
        if let pbps_model::ManagedType::Domain { checks, .. } = &mut next {
            for name in gone.keys().filter(|name| !kept.contains_key(*name)) {
                checks.remove(name);
            }
            for (name, text) in kept.iter().filter(|(name, _)| !gone.contains_key(*name)) {
                checks.insert(name.clone(), text.clone());
            }
        }
        **from = start;
        **to = next.clone();
        current.insert(uid.clone(), next);
    }
}

fn module_order(
    cs: &PlanningPlan,
    found: &BTreeMap<ModuleId, Vec<Dependent>>,
    declared: &Schema,
    sources: Sources<'_>,
    dialect: &dyn Dialect,
) -> Result<Vec<Order>, String> {
    Weave {
        roots: dropped_modules(cs)
            .into_iter()
            .map(|(root, _)| root)
            .collect(),
        found: ModuleAdapter::new(found),
        declared,
        sources,
        dialect,
        partitions: standing_partitions(declared, cs),
        parents: cs.boundaries.parents(),
        // Orders only; it adds no check to put back.
        skips: &BTreeMap::new(),
        rebuilt_routines: BTreeSet::new(),
    }
    .order(&cs.changes)
}

/// [`weave`] as an expansion (#1958): for each dependent of each module the
/// plan drops, the steps that put it on the right side of the drop, one
/// obligation at a time in `found`'s order.
struct Weave<'a> {
    /// The modules the plan dropped before any rewrite: a split leaves a
    /// dependent view's drop behind, which is not a root of its own.
    roots: Vec<ModuleId>,
    found: ModuleAdapter<'a>,
    declared: &'a Schema,
    sources: Sources<'a>,
    dialect: &'a dyn Dialect,
    parents: BTreeSet<pbps_model::Uid>,
    partitions: Partitions,
    /// The `revalidate: skip` reason of each declared module that has one
    /// (#2563 slice 3).
    skips: &'a BTreeMap<ModuleId, String>,
    /// The functions and procedures the plan drops and creates again: the
    /// only modules whose `revalidate: skip` answers for a check put back
    /// around them. A view cannot carry the answer (#3383 review).
    rebuilt_routines: BTreeSet<ModuleId>,
}

/// What a dependent of a dropped module still needs.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Need {
    /// One change edits it in place, which cannot be on both sides.
    Split { root: ModuleId, k: usize },
    /// Gone before the module's drop.
    Removed { root: ModuleId, k: usize },
    /// Back after the module's create.
    Restored { root: ModuleId, k: usize },
}

/// A need, with the dependent named.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Named {
    need: Need,
    described: String,
}

impl std::fmt::Display for Named {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.need {
            Need::Split { root, .. } => write!(
                f,
                "{} is edited in one step and has to be split around `{root}`",
                pbps_model::escape::Escaped(&self.described),
                root = root.shown()
            ),
            Need::Removed { root, .. } => {
                write!(
                    f,
                    "{} has to be gone before `{root}` is dropped",
                    pbps_model::escape::Escaped(&self.described),
                    root = root.shown()
                )
            }
            Need::Restored { root, .. } => write!(
                f,
                "{} has to come back after `{root}` is created",
                pbps_model::escape::Escaped(&self.described),
                root = root.shown()
            ),
        }
    }
}

/// The table checks added after `earliest`: without the plan's projection,
/// every one a rebuilt routine could judge (#3383 review).
fn sealed_after(changes: &[PlannedChange], earliest: Option<usize>) -> Vec<usize> {
    let Some(earliest) = earliest else {
        return Vec::new();
    };
    changes
        .iter()
        .enumerate()
        .skip(earliest + 1)
        .filter(|(_, p)| {
            matches!(
                p.change,
                Change::Constraint(ConstraintChange::AddCheck { .. })
            )
        })
        .map(|(j, _)| j)
        .collect()
}

/// Marks the steps `rebuilt`; a `skip` stays as the user wrote it.
fn seal(changes: &mut [PlannedChange], steps: Vec<usize>) {
    for j in steps {
        let revalidate = &mut changes[j].strategy.revalidate;
        if revalidate.is_rows() {
            *revalidate = pbps_model::Revalidate::Rebuilt;
        }
    }
}

impl Weave<'_> {
    /// Marks a check put back around the routines the plan rebuilds (#2563
    /// slice 3) for the plan's report and, when every one of them says
    /// `revalidate: skip`, has the emitter add it `NOT VALID` (DEC-2563.13).
    /// Decided from every rebuilt routine whose dependents include the check
    /// (`catalog`, as the catalog names it), not from the one whose
    /// obligation happened to weave it (#3383 review). Only a check judges
    /// rows; an index or a default put back the same way has nothing to
    /// revalidate.
    /// Seals every table check added after a routine it calls is rebuilt
    /// as `Rebuilt`, whoever placed it: the weave's own restoration, or the
    /// differ's step for an edited check, moved or already in place. Each is
    /// validated by the new routine, and a count before apply would run the
    /// old one (#3383 review). A `skip` is never widened to such a step: an
    /// edited predicate is a new judgement, validated in full.
    fn seal_rebuilt(&self, changes: &mut [PlannedChange]) {
        let is_check = |d: &&Dependent| {
            matches!(
                d.holds,
                Holds::TablePart {
                    part: Part::Check(_),
                    ..
                }
            )
        };
        // Most plans rebuild no routine with a table check over it; they
        // should not pay for a projection of the whole plan (#3383 review).
        if !self.rebuilt_routines.iter().any(|root| {
            self.found
                .get(root)
                .into_iter()
                .flatten()
                .any(|d| is_check(&d))
        }) {
            return;
        }
        // Where each module is last created or altered, in one pass rather
        // than one search per routine (#3383 review).
        let mut last_built: BTreeMap<&ModuleId, usize> = BTreeMap::new();
        for (i, p) in changes.iter().enumerate() {
            if let Change::Module(
                ModuleChange::AlterModule { id, .. } | ModuleChange::CreateModule { id, .. },
            ) = &p.change
            {
                last_built.insert(id, i);
            }
        }
        let Ok(view) = Projection::of(
            &self.sources,
            changes,
            self.declared,
            self.found.dependents(),
            &self.parents,
        ) else {
            // The seal only gives up an early count, so a projection it
            // cannot build must not refuse a plan the weave has ordered
            // (#3383 review). Without one it cannot tell which check a
            // routine judges, so it seals every check added after the
            // earliest rebuild: each is still validated by its `ADD`.
            let earliest = self
                .rebuilt_routines
                .iter()
                .filter_map(|root| last_built.get(root).copied())
                .min();
            seal(changes, sealed_after(changes, earliest));
            return;
        };
        let parts = projected_parts(changes);
        let mut sealed = Vec::new();
        for root in &self.rebuilt_routines {
            let Some(&rebuilt_at) = last_built.get(root) else {
                continue;
            };
            for d in self.found.get(root).into_iter().flatten().filter(is_check) {
                if let Some(j) = find(&view, &parts, &d.holds, &self.partitions, RESTORES)
                    .filter(|j| *j > rebuilt_at)
                {
                    sealed.push(j);
                }
            }
        }
        seal(changes, sealed);
    }

    fn put_back(&self, added: &mut PlannedChange, catalog: &Holds, declared: &Holds) {
        let check = matches!(
            declared,
            Holds::DomainCheck { .. }
                | Holds::TablePart {
                    part: Part::Check(_),
                    ..
                }
        );
        if !check {
            return;
        }
        let roots: Vec<(ModuleId, Option<String>)> = self
            .found
            .roots_of(catalog)
            .filter(|root| self.rebuilt_routines.contains(*root))
            .map(|root| (root.clone(), self.skips.get(root).cloned()))
            .collect();
        let unvalidated = self.dialect.puts_checks_back_unvalidated();
        if !roots.is_empty() {
            // A skip is honoured only where the engine can add the check
            // unvalidated; elsewhere the step is validated as written, and the
            // seal says so (DEC-2563.14).
            added.strategy.revalidate =
                if unvalidated && roots.iter().all(|(_, skip)| skip.is_some()) {
                    pbps_model::Revalidate::Skip
                } else {
                    pbps_model::Revalidate::Rebuilt
                };
        }
        // The remark's line exists to offer `revalidate: skip` or show its
        // reason; where the engine has no such form, the step and its cost
        // estimate say all there is (DEC-2563.14).
        if unvalidated {
            added
                .remarks
                .push(pbps_model::adoption::Remark::PutBack { roots });
        }
    }

    /// The dependents of `root`, in the order they are answered: a
    /// partitioned parent's index last, so that it is restored first. Each
    /// restoration is placed right after the module's create, ahead of the
    /// ones placed before it. Built after a partition's own index of its
    /// shape, it would take that as its clone (DEC-1688.1, #1745 review).
    /// Nothing depends on an index, so their drops may go in any order.
    fn ordered(&self, root: &ModuleId) -> Vec<(usize, &Dependent)> {
        let Some(deps) = self.found.get(root) else {
            return Vec::new();
        };
        let parents_index = |d: &Dependent| {
            matches!(&d.holds, Holds::TablePart { table, part: Part::Index(_) }
                if !self.partitions.of_parent(table).is_empty())
        };
        deps.iter()
            .enumerate()
            .filter(|(_, d)| !parents_index(d))
            .chain(deps.iter().enumerate().filter(|(_, d)| parents_index(d)))
            .collect()
    }

    fn dependent(&self, root: &ModuleId, k: usize) -> Result<&Dependent, String> {
        self.found
            .get(root)
            .and_then(|deps| deps.get(k))
            .ok_or_else(|| format!("`{root}` has no dependent {k}", root = root.shown()))
    }

    /// The first thing `d` still needs around `root`, as the plan stands.
    fn need(
        &self,
        changes: &[PlannedChange],
        root: &ModuleId,
        k: usize,
        d: &Dependent,
    ) -> Result<Option<Need>, String> {
        let view = Projection::of(
            &self.sources,
            changes,
            self.declared,
            self.found.dependents(),
            &self.parents,
        )?;
        let parts = projected_parts(changes);
        let partitions = &self.partitions;
        if find(&view, &parts, &d.holds, partitions, EDITS)
            .is_some_and(|i| in_place_parts(&changes[i].change).is_some())
        {
            return Ok(Some(Need::Split {
                root: root.clone(),
                k,
            }));
        }
        let Some(at) = span(changes, root) else {
            return Ok(None);
        };
        if attached_at(changes, &d.holds).is_some_and(|i| i < at.drop_at) {
            return Ok(None);
        }
        // Taken away with its table or column before the module goes:
        // already removed, and nothing to put back, since the declarations
        // no longer have its owner.
        if find(&view, &parts, &d.holds, partitions, REMOVES_WITH_OWNER)
            .is_some_and(|i| i < at.drop_at)
        {
            return Ok(None);
        }
        // A policy explicitly removed, or removed with its table, needs
        // ordering, never an automatic rebuild. Final catalog edges place the
        // release before the routine even when the differ put it later.
        if matches!(
            d.holds,
            Holds::TablePart {
                part: Part::Policy(_),
                ..
            }
        ) && (find(&view, &parts, &d.holds, partitions, REMOVES_WITH_OWNER).is_some()
            || find(&view, &parts, &d.holds, partitions, REMOVES).is_some())
        {
            return Ok(None);
        }
        let removed_at = match find(&view, &parts, &d.holds, partitions, REMOVES) {
            Some(i) if i < at.drop_at => i,
            Some(_) | None => {
                return Ok(Some(Need::Removed {
                    root: root.clone(),
                    k,
                }));
            }
        };
        // Its owner dropped by this plan, even after the module: then what
        // the declarations hold under the same name is the part of a new
        // table or column, created with it, and not this dependent kept.
        if find(&view, &parts, &d.holds, partitions, REMOVES_WITH_OWNER).is_some() {
            return Ok(None);
        }
        let Some(kept) = as_declared(&view, d) else {
            return Ok(None);
        };
        if !kept.managed(self.declared) {
            return Ok(None);
        }
        let after = at.create_at.unwrap_or(removed_at);
        match find(&view, &parts, &d.holds, partitions, RESTORES) {
            Some(j) if j > after => Ok(None),
            Some(_) | None => Ok(Some(Need::Restored {
                root: root.clone(),
                k,
            })),
        }
    }
}

impl Expansion for Weave<'_> {
    type Obligation = Named;

    fn bind_inputs(
        &self,
        operations: &pbps_model::operation::Operations,
    ) -> Result<pbps_model::operation::Operations, String> {
        let changes: Vec<_> = operations.iter().map(|op| op.planned().clone()).collect();
        let view = Projection::of(
            &self.sources,
            &changes,
            self.declared,
            self.found.dependents(),
            &self.parents,
        )?;
        Ok(view.bind_inputs(operations))
    }

    fn rule(&self) -> &'static str {
        "weave"
    }

    fn unmet(&self, changes: &[PlannedChange]) -> Result<Vec<Named>, String> {
        let mut out = Vec::new();
        for root in &self.roots {
            for (k, d) in self.ordered(root) {
                // Placed by the drop's edges: see `order`.
                if is_generated(&d.holds) {
                    continue;
                }
                if let Some(need) = self.need(changes, root, k, d)? {
                    out.push(Named {
                        need,
                        described: d.described.clone(),
                    });
                }
            }
        }
        Ok(out)
    }

    fn expand(&self, changes: &[PlannedChange], named: &Named) -> Result<Rewrite, String> {
        let partitions = &self.partitions;
        let dialect = self.dialect;
        let view = Projection::of(
            &self.sources,
            changes,
            self.declared,
            self.found.dependents(),
            &self.parents,
        )?;
        let parts = projected_parts(changes);
        match &named.need {
            Need::Split { root, k } => {
                let d = self.dependent(root, *k)?;
                let at = find(&view, &parts, &d.holds, partitions, EDITS)
                    .ok_or_else(|| format!("{named}: nothing edits it in place"))?;
                let (removal, restoration) = in_place_parts(&changes[at].change)
                    .ok_or_else(|| format!("{named}: its edit does not split"))?;
                Ok(Rewrite::Split {
                    at,
                    parts: Box::new([planned(removal, dialect), planned(restoration, dialect)]),
                    tail: Vec::new(),
                    reason: format!(
                        "{} depends on `{root}`",
                        pbps_model::escape::Escaped(&d.described),
                        root = root.shown()
                    ),
                })
            }
            Need::Removed { root, k } => {
                let d = self.dependent(root, *k)?;
                let at = span(changes, root).ok_or_else(|| format!("{named}: no drop"))?;
                let reason = format!(
                    "{} depends on `{root}`, which this plan {}",
                    pbps_model::escape::Escaped(&d.described),
                    match edit_at(changes, &at, dialect) {
                        ModuleEdit::InPlace => "changes in place",
                        ModuleEdit::Rebuilt | ModuleEdit::Dropped => "drops",
                    },
                    root = root.shown()
                );
                match find(&view, &parts, &d.holds, partitions, REMOVES) {
                    // Moved to the module's drop, ahead of everything from
                    // the drop to where the plan had it, and written with the
                    // names in force there (DEC-1958.2).
                    Some(i) => {
                        let mut moved = changes[i].clone();
                        respell_at(
                            &mut moved,
                            &d.holds,
                            &view,
                            At::Before(at.drop_at),
                            Intent::Release,
                            dialect,
                        )?;
                        Ok(Rewrite::Add {
                            added: Vec::new(),
                            respelled: vec![(i, moved)],
                            edges: (at.drop_at..i)
                                .map(|c| catalog(expand::Step::Plan(i), expand::Step::Plan(c)))
                                .collect(),
                        })
                    }
                    None => {
                        // Named as it is where it goes: before the module's
                        // drop, after any rename the plan makes ahead of that.
                        let here = Dependent {
                            described: d.described.clone(),
                            holds: named_at(
                                &view,
                                At::Before(at.drop_at),
                                &d.holds,
                                Intent::Release,
                            )
                            .ok_or_else(|| {
                                format!(
                                    "{}: physical source is unavailable",
                                    pbps_model::escape::Escaped(&d.described)
                                )
                            })?,
                        };
                        let final_name = as_declared(&view, d).unwrap_or_else(|| here.clone());
                        let change = removal_of(
                            &final_name,
                            self.declared,
                            self.sources.after,
                            template_location(
                                &view,
                                &d.holds,
                                At::Before(at.drop_at),
                                Intent::Release,
                            ),
                        )?;
                        let mut added = planned(change, dialect);
                        respell(&mut added, &here.holds, dialect);
                        Ok(Rewrite::Add {
                            added: vec![Added::Teardown(Addition {
                                of: at.drop_at,
                                change: added,
                                anchor: Anchor::Before(at.drop_at),
                                reason,
                            })],
                            respelled: Vec::new(),
                            edges: vec![catalog(
                                expand::Step::Added(0),
                                expand::Step::Plan(at.drop_at),
                            )],
                        })
                    }
                }
            }
            Need::Restored { root, k } => {
                let d = self.dependent(root, *k)?;
                let at = span(changes, root).ok_or_else(|| format!("{named}: no drop"))?;
                let removed_at = find(&view, &parts, &d.holds, partitions, REMOVES)
                    .ok_or_else(|| format!("{named}: it is not removed"))?;
                let after = at.create_at.unwrap_or(removed_at);
                let kept = as_declared(&view, d)
                    .ok_or_else(|| format!("{named}: the declarations do not keep it"))?;
                match find(&view, &parts, &d.holds, partitions, RESTORES) {
                    // Moved to right after the module's create, behind
                    // everything from where the plan had it to the create.
                    Some(j) => {
                        let mut moved = changes[j].clone();
                        respell_at(
                            &mut moved,
                            &d.holds,
                            &view,
                            boundary(changes, after + 1),
                            Intent::Restore,
                            dialect,
                        )?;
                        Ok(Rewrite::Add {
                            added: Vec::new(),
                            respelled: vec![(j, moved)],
                            edges: (j + 1..=after)
                                .map(|c| restoring(expand::Step::Plan(c), expand::Step::Plan(j)))
                                .collect(),
                        })
                    }
                    None if at.create_at.is_some() => {
                        let here_at = boundary(changes, after + 1);
                        let here = named_at(&view, here_at, &d.holds, Intent::Restore).ok_or_else(
                            || {
                                format!(
                                    "{}: physical source is unavailable",
                                    pbps_model::escape::Escaped(&d.described)
                                )
                            },
                        )?;
                        let change = restoration_of(
                            &kept,
                            self.declared,
                            self.sources.after,
                            template_location(&view, &d.holds, here_at, Intent::Restore),
                        )?;
                        let mut added = planned(change, dialect);
                        respell(&mut added, &here, dialect);
                        self.put_back(&mut added, &d.holds, &kept.holds);
                        Ok(Rewrite::Add {
                            added: vec![Added::Restoration(Addition {
                                of: after,
                                change: added,
                                anchor: Anchor::After(after),
                                reason: format!(
                                    "{} depends on `{root}`, which this plan {}",
                                    pbps_model::escape::Escaped(&d.described),
                                    match edit_at(changes, &at, dialect) {
                                        ModuleEdit::InPlace => "changes in place",
                                        ModuleEdit::Rebuilt | ModuleEdit::Dropped => "rebuilds",
                                    },
                                    root = root.shown()
                                ),
                            })],
                            respelled: Vec::new(),
                            edges: vec![restoring(
                                expand::Step::Plan(after),
                                expand::Step::Added(0),
                            )],
                        })
                    }
                    None => Err(format!(
                        "`{root}` is dropped by this plan, and {} depends on it and is kept by \
                         the declarations. Remove the dependency from its declaration, or keep \
                         `{root}`, and plan again.",
                        pbps_model::escape::Escaped(&d.described),
                        root = root.shown()
                    )),
                }
            }
        }
    }

    /// A module's drop after what releases its generated-column dependents:
    /// the expression change that stops calling it, or the drop of the column
    /// or its table (DEC-1168.1), and after the drop of a module that depends
    /// on it, which may itself follow its own releases. An edge from each, so
    /// `settle` sinks the drop to right after the last (DEC-1958.2), with the
    /// removals and restorations the rewrites placed held around it.
    ///
    /// The drop moves, not the release. A release keeps the place the differ
    /// gave it, after the column additions, renames, retypes and relaxations
    /// its new expression may need, which a release moved up to the module's
    /// drop would run ahead of. What the drop leaves behind is a function
    /// whose own body reads a column the plan drops or retypes before the
    /// release, which only the engine can tell and refuses inside the
    /// transaction. A module rebuilt in place is already after both.
    fn order(&self, changes: &[PlannedChange]) -> Result<Vec<Order>, String> {
        let view = Projection::of(
            &self.sources,
            changes,
            self.declared,
            self.found.dependents(),
            &self.parents,
        )?;
        let parts = projected_parts(changes);
        let partitions = &self.partitions;
        let mut edges = Vec::new();
        for root in &self.roots {
            let Some(at) = span(changes, root) else {
                continue;
            };
            // A held routine drop must take its paired create with it.
            if let Some(create) = at.create_at.filter(|i| *i != at.drop_at) {
                edges.push(catalog(
                    expand::Step::Plan(at.drop_at),
                    expand::Step::Plan(create),
                ));
            }
            for d in self.found.get(root).map_or(&[][..], Vec::as_slice) {
                let release = match &d.holds {
                    Holds::TablePart {
                        part: Part::Generated(_),
                        ..
                    } => find(&view, &parts, &d.holds, partitions, REMOVES)
                        .or_else(|| find(&view, &parts, &d.holds, partitions, REMOVES_WITH_OWNER)),
                    Holds::Module(_) => find(&view, &parts, &d.holds, partitions, REMOVES),
                    Holds::TablePart {
                        part: Part::Policy(_),
                        ..
                    } => find(&view, &parts, &d.holds, partitions, REMOVES)
                        .or_else(|| find(&view, &parts, &d.holds, partitions, REMOVES_WITH_OWNER)),
                    Holds::TablePart { .. }
                    | Holds::DomainCheck { .. }
                    | Holds::Unrepresentable(_) => None,
                };
                if let Some(i) = release.filter(|i| *i != at.drop_at) {
                    edges.push(catalog(
                        expand::Step::Plan(i),
                        expand::Step::Plan(at.drop_at),
                    ));
                }
                if is_generated(&d.holds) {
                    continue;
                }
                // What the rewrites established, re-derived, so a drop that
                // sinks after a release takes its restorations with it and
                // never passes a removal (#1958 review). Only edges the order
                // already runs forward: they hold it, never reverse it.
                if let Some(i) =
                    find(&view, &parts, &d.holds, partitions, REMOVES).filter(|i| *i < at.drop_at)
                {
                    edges.push(catalog(
                        expand::Step::Plan(i),
                        expand::Step::Plan(at.drop_at),
                    ));
                }
                if let Some(create) = at.create_at
                    && let Some(j) =
                        find(&view, &parts, &d.holds, partitions, RESTORES).filter(|j| *j > create)
                {
                    edges.push(restoring(expand::Step::Plan(create), expand::Step::Plan(j)));
                }
            }
        }
        Ok(edges)
    }
}

/// What the catalog says depends on what, with the order it sets.
fn catalog(before: expand::Step, after: expand::Step) -> Order {
    Order {
        before,
        after,
        source: Source::Catalog,
        reason: OrderReason::Structural,
    }
}

/// A restoration after what it is restored around.
fn restoring(before: expand::Step, after: expand::Step) -> Order {
    Order {
        before,
        after,
        source: Source::Catalog,
        reason: OrderReason::Restoration,
    }
}

fn is_generated(holds: &Holds) -> bool {
    matches!(
        holds,
        Holds::TablePart {
            part: Part::Generated(_),
            ..
        }
    )
}

/// The columns whose default a row this plan writes takes: an insert that
/// omits the column (its `defaults`), and an update that sets it back to its
/// default (#1030). A default these rows need has to be in place before them.
/// Any other write, an update of another column or an insert that spells this
/// one, leaves the default free to move after a rebuilt function.
#[allow(clippy::wildcard_enum_match_arm)]
fn defaults_taken_by_rows(cs: &ChangeSet) -> std::collections::BTreeSet<ColumnRef> {
    let mut out = std::collections::BTreeSet::new();
    for p in &cs.changes {
        match &p.change {
            Change::Row(RowChange::InsertRow {
                table, defaults, ..
            }) => {
                for column in defaults.keys() {
                    out.insert(ColumnRef::new(table.clone(), column.clone()));
                }
            }
            Change::Row(RowChange::UpdateRow { table, columns, .. }) => {
                for (column, (_, after)) in columns {
                    if matches!(after, pbps_model::Cell::Default(_)) {
                        out.insert(ColumnRef::new(table.clone(), column.clone()));
                    }
                }
            }
            _ => {}
        }
    }
    out
}

/// Where the last function create is, when the plan creates or rebuilds a
/// function; `None` when it does neither, and nothing has to follow a create.
#[allow(clippy::wildcard_enum_match_arm)]
fn last_function_create(cs: &ChangeSet) -> Option<usize> {
    // A function new to the database binds what calls it exactly as a rebuilt
    // one does: a check, default or generation expression the differ put
    // ahead of its `CREATE FUNCTION` names a function not there yet, and the
    // engine refuses it (DEC-942.1).
    let created = cs.changes.iter().any(|p| {
        matches!(&p.change, Change::Module(ModuleChange::CreateModule { module, .. }) if module.kind == ModuleKind::Function)
    });
    // A routine the plan drops and creates counts when either side is a
    // function. The created side counts because a procedure that becomes a
    // function is a `DropModule` of the procedure and a `CreateModule` of the
    // function under one id, and whatever calls the new function has to follow
    // its create (#1024). The dropped side counts too: a function that becomes
    // a procedure leaves nothing of its own to call, but the same revision may
    // create another function that a new check calls, and judging by the
    // created kind alone stopped moving that check (#1047).
    let rebuilt = dropped_modules(cs).into_iter().any(|(id, dropped)| {
        cs.changes.iter().any(|p| match &p.change {
            Change::Module(ModuleChange::AlterModule { id: x, module, .. })
            | Change::Module(ModuleChange::CreateModule { id: x, module }) => {
                *x == id && (dropped == ModuleKind::Function || module.kind == ModuleKind::Function)
            }
            _ => false,
        })
    });
    if !rebuilt && !created {
        return None;
    }
    cs.changes.iter().rposition(|p| match &p.change {
        Change::Module(ModuleChange::AlterModule { module, .. })
        | Change::Module(ModuleChange::CreateModule { module, .. }) => {
            module.kind == ModuleKind::Function
        }
        _ => false,
    })
}

/// Every function this plan creates or rebuilds, by the bare name a call
/// spells, with the position of its create.
#[allow(clippy::wildcard_enum_match_arm)]
fn function_creates(cs: &ChangeSet) -> Vec<(String, usize)> {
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

/// Whether `text` may call one of `functions`: the function's bare name
/// occurs in it as code, by the engine's lexer, or in a literal's contents,
/// which an OID-alias type such as `regprocedure` resolves to the function
/// (`pbps_pg::generated::may_call`, DEC-1364.1). Which function a call binds
/// to is not known without parsing it (DECISIONS 174), so a name in another
/// schema, or a column, field or word of the same name, counts too. A false
/// yes costs a later position; a false no would put the call ahead of the
/// create the engine needs.
fn calls_one_of(text: &str, functions: &[(String, usize)], dialect: &dyn Dialect) -> bool {
    functions
        .iter()
        .any(|(name, _)| dialect.generation_may_call(text, name))
}

/// The expression text an index holds: its filter and its expression keys.
fn index_text(index: &pbps_model::Index) -> String {
    let mut parts: Vec<&str> = index.filter.iter().map(String::as_str).collect();
    parts.extend(index.columns.iter().filter_map(|c| c.key.expression()));
    parts.join(" , ")
}

/// The expression an added column carries: its default or its generation
/// expression. The engine refuses both together (DEC-1168.1).
fn column_expression(column: &pbps_model::Column) -> Option<&str> {
    match &column.value_source {
        ValueSource::Default(default) => Some(default),
        ValueSource::Generated(generated) => Some(&generated.expression),
        ValueSource::None | ValueSource::Identity(_) | ValueSource::Sequence(_) => None,
    }
}

/// Splits a table this plan creates, ahead of a function it creates or
/// rebuilds, into the table and its parts that may call that function as
/// separate changes, so that [`after_the_rebuilds`] can move them after the
/// function (#1027, DEC-942.1, DEC-1364.1). Returns how many changes it added.
///
/// The differ writes a new table as one `CreateTable` carrying its checks,
/// indexes and column defaults, and emits them together. Moving that change
/// is not an option, since views and routines may read the table. So its
/// checks become `AddCheck`, its indexes that hold an expression (a filter
/// or an expression key, DEC-1169.2) `AddIndex`, and its column defaults
/// `AlterColumnDefault`, each right after the table, when their text names a
/// function the plan creates or rebuilds. The same rule as for an existing
/// table then places them. A part whose text names none stays in the table,
/// where nothing it calls is missing. An index over plain columns stays in the
/// table: it holds no expression. A default stays when a row the plan
/// writes takes it (an insert that omits the column, an update that sets it
/// back to its default, #1030), and when no ids file names the column, since
/// `AlterColumnDefault` needs its uid.
///
/// A new generated table's typed column parts are expanded first, retaining
/// declaration order (DEC-1503.1). Its parts finish CREATE with creation risks
/// only before the first row write in the final order (DEC-1503.4).
/// Other added checks keep the existing
/// constraint approval, where the approver sees a separately added step.
/// Unsplittable generations retain their whole-table hold when the connected
/// capability cannot install an expression on the complete column shape.
///
/// A partitioned table's default split out this way reaches every partition
/// when it is set, measured on 16 and 18, a new partition's own default
/// included: [`after_their_parents_defaults`] sets each own default again
/// after it (#1588).
// The complement is every change that writes no rows.
#[allow(clippy::wildcard_enum_match_arm)]
pub fn split_new_tables(
    cs: &mut PlanningPlan,
    ids: &[&IdsFile],
    deps: &ModuleDeps,
    dialect: &dyn Dialect,
) -> Result<usize, String> {
    expand_new_tables(cs, ids, deps, dialect)
}

fn expand_new_tables(
    cs: &mut PlanningPlan,
    ids: &[&IdsFile],
    deps: &ModuleDeps,
    dialect: &dyn Dialect,
) -> Result<usize, String> {
    let empty = IdsFile::default();
    let generated =
        crate::order::generated::expand(cs, ids.first().copied().unwrap_or(&empty), deps, dialect)?;
    if last_function_create(cs).is_none() {
        return Ok(0);
    }
    let taken = defaults_taken_by_rows(cs);
    let functions = function_creates(cs);
    let rule = crate::order::new_tables::NewTables {
        ids,
        functions: &functions,
        taken: &taken,
        dialect,
    };
    let before = cs.changes.len();
    *cs = expand(crate::order::take(cs), &rule, expand::FACTOR)?.changes;
    Ok(generated + cs.changes.len() - before)
}

/// Sets each partition's own default again after its parent's (#1588,
/// DEC-1581.1). Returns how many changes it added.
///
/// A partitioned table's `ALTER COLUMN … SET DEFAULT` reaches every
/// partition and overwrites a partition's own default on that column, and its
/// `DROP DEFAULT` takes it away, measured on 16 and 18. A parent's default this
/// plan sets, put back around a rebuild by [`weave`] or split out of a new
/// table by [`split_new_tables`], is therefore followed by every declared
/// partition's own default on that column, whether or not it calls the
/// function: one the plan already sets ahead of the parent's is moved after
/// it, and one it does not set is added. A partition created after the
/// parent's default needs neither, since its `CREATE` sets its own.
///
/// `ONLY` on the parent would leave the partitions alone, but it would also
/// leave a new partition without the parent's copy, and the parent's own
/// change is the parent's to spell (#1546). A parent's own default change is
/// planned on the parent, and its partitions' own defaults set again after it
/// by the differ, `DROP DEFAULT` included (DEC-1687.1).
/// A parent's new index ahead of every partition index it could take as its
/// clone, wherever the passes before left them (DEC-1688.1, #1745 review,
/// DEC-1967.2). The differ ranks the parent's first and the weave restores it
/// first, but a partition's own index that calls a rebuilt function can still
/// come ahead of the parent's restoration.
///
/// An edge from the parent's index to each partition index it might adopt
/// (`may_adopt`, DEC-1671.1), and none to one it could not, which `settle`
/// orders: the partition's index sinks to right after the parent's. What rests on it
/// between them sinks with it, by the same edges [`rests_on`] reads: a
/// foreign key on a unique one, a literal naming it, a replica identity on
/// it. What the parent's index needs runs before it already. A partition's
/// index the parent's rests on is a cycle no order satisfies, refused by name,
/// as is one that would carry a change that could create a table, a column
/// or a module: what rests on that is not read.
///
/// A parent's new exclusion also comes after every removal (a drop, or the drop
/// half of a redefinition or of a rebuild around it) of a partition's own
/// exclusion it might take (`may_adopt_exclusion`): the engine makes the own
/// the parent's inherited clone when the add runs, and refuses the drop of an
/// inherited constraint (measured on 18.7, DEC-2448.7). The differ's classes
/// already put a drop ahead of an add; the edge keeps that when a pass before
/// moved the add. An index has no such edge: its drop is a class-2 change as
/// the exclusion's is, and only the differ's class order puts it first.
pub fn before_its_partitions_indexes(
    cs: &mut PlanningPlan,
    declared: &Schema,
    dialect: &dyn Dialect,
) -> Result<(), String> {
    // The index or exclusion an adding change builds: a parent's can take a
    // partition's own of the same kind as its clone (DEC-2448.6 for an
    // exclusion, where `from: None` is an add and a drop adopts nothing).
    enum Building<'a> {
        Index(&'a pbps_model::Index),
        Exclusion(&'a pbps_model::ExclusionConstraint),
    }
    #[allow(clippy::wildcard_enum_match_arm)]
    fn added(c: &Change) -> Option<(TableName, Building<'_>)> {
        match c {
            Change::Index(IndexChange::AddIndex { table, index, .. }) => {
                Some((table.clone(), Building::Index(index)))
            }
            Change::Constraint(ConstraintChange::SetExclusion {
                table,
                from: None,
                to: Some(x),
                ..
            }) => Some((table.clone(), Building::Exclusion(x))),
            _ => None,
        }
    }
    // The exclusion a change removes or replaces: a drop, and the drop half of a
    // redefinition, which the differ emits as a drop and an add.
    #[allow(clippy::wildcard_enum_match_arm)]
    fn removed(c: &Change) -> Option<(TableName, &pbps_model::ExclusionConstraint)> {
        match c {
            Change::Constraint(ConstraintChange::SetExclusion {
                table,
                from: Some(old),
                ..
            }) => Some((table.clone(), old)),
            _ => None,
        }
    }
    let partition_of = |parent: &TableName, table: &TableName| {
        declared
            .tables
            .get(table)
            .and_then(|t| t.partition_of.as_ref())
            .is_some_and(|of| of.parent == *parent)
    };
    let adoptable_by = |parent: &TableName, mine: &Building<'_>, c: &Change| {
        let Some((table, own)) = added(c) else {
            return false;
        };
        partition_of(parent, &table)
            && match (mine, own) {
                (Building::Index(p), Building::Index(o)) => {
                    crate::schema_diff::may_adopt(p, o, dialect)
                }
                (Building::Exclusion(p), Building::Exclusion(o)) => {
                    crate::schema_diff::may_adopt_exclusion(p, o, dialect)
                }
                (Building::Index(_), Building::Exclusion(_))
                | (Building::Exclusion(_), Building::Index(_)) => false,
            }
    };
    // Changes a partition's index may carry past the parent's: none creates
    // a table, a column or a module.
    let crossable = |c: &Change| {
        matches!(
            c,
            Change::Index(IndexChange::AddIndex { .. })
                | Change::Index(IndexChange::DropIndex { .. })
                | Change::Index(IndexChange::SetIndexStorageParameters { .. })
                | Change::Constraint(_)
                | Change::Policy(_)
                | Change::TableProperty(TablePropertyChange::SetReplicaIdentity { .. })
                | Change::Permission(_)
        )
    };
    let mut schedule = Schedule::new(cs.changes.len());
    // The stretch a partition's index may sink through: from the first one
    // ahead of a parent's that could take it, to the last such parent's.
    let mut stretch: Option<(usize, usize)> = None;
    let mut adoptions: Vec<(usize, usize)> = Vec::new();
    // A partition's own exclusion the plan removes or replaces, and the parent's new
    // one that could take it: the removal first, or the engine refuses it as a drop of
    // an inherited constraint (measured on 18.7, DEC-2448.7).
    let mut removals: Vec<(usize, usize)> = Vec::new();
    for (k, p) in cs.changes.iter().enumerate() {
        let Some((parent, mine)) = added(&p.change) else {
            continue;
        };
        if let Building::Exclusion(parents) = &mine {
            for (j, q) in cs.changes.iter().enumerate() {
                if let Some((table, old)) = removed(&q.change)
                    && partition_of(&parent, &table)
                    && crate::schema_diff::may_adopt_exclusion(parents, old, dialect)
                {
                    schedule.edge(j, k, Source::Effect, OrderReason::Structural);
                    removals.push((j, k));
                }
            }
        }
        for (j, q) in cs.changes.iter().enumerate() {
            if adoptable_by(&parent, &mine, &q.change) {
                schedule.edge(k, j, Source::Effect, OrderReason::Structural);
                adoptions.push((k, j));
                if j < k {
                    stretch = Some(stretch.map_or((j, k), |(lo, hi)| (lo.min(j), hi.max(k))));
                }
            }
        }
    }
    if stretch.is_none() && removals.is_empty() {
        return Ok(());
    }
    if let Some((lo, hi)) = stretch {
        for later in lo..=hi {
            for earlier in lo..later {
                if rests_on(
                    &cs.changes[later].change,
                    &cs.changes[earlier].change,
                    dialect,
                ) {
                    schedule.edge(earlier, later, Source::Effect, OrderReason::Structural);
                }
            }
        }
    }
    // A change that could create a table, a column or a module is not
    // carried: `rests_on` does not read what rests on it in turn, as a caller
    // on its callee or an index on its table. An edge keeps it ahead of the
    // parent's index, so carrying it is a cycle, refused as the hoist refused
    // passing it.
    let mut held: Vec<(usize, usize)> = Vec::new();
    for &(k, j) in adoptions.iter().filter(|(k, j)| j < k) {
        for (c, carried) in cs.changes.iter().enumerate().take(k).skip(j + 1) {
            if !crossable(&carried.change) {
                schedule.edge(c, k, Source::Effect, OrderReason::Structural);
                held.push((k, c));
            }
        }
    }
    let settled = match schedule.settle(cs.clone()) {
        Ok(settled) => settled,
        Err(crate::order::Refusal::Cycle { members, .. }) => {
            // `k` is a parent's `AddIndex`, as every adoption's first end is.
            let named = |i: usize| {
                if let Change::Index(IndexChange::AddIndex { table, name, .. })
                | Change::Constraint(ConstraintChange::SetExclusion { table, name, .. }) =
                    &cs.changes[i].change
                {
                    (name.shown().to_string(), table.shown().to_string())
                } else {
                    (
                        pbps_model::escape::Escaped(&cs.changes[i].change.subject()).to_string(),
                        String::new(),
                    )
                }
            };
            let refused = |k: usize, why: String| {
                let (name, parent) = named(k);
                format!(
                    "the index `{name}` on {parent} is built after a partition's own index it \
                     could take as its clone, and cannot be moved ahead of it: {why}; make the \
                     partition's index and this change in separate plans"
                )
            };
            // A partition's index carrying a change it may not.
            if let Some(&(k, c)) = held
                .iter()
                .find(|(k, c)| members.contains(k) && members.contains(c))
            {
                return Err(refused(
                    k,
                    format!(
                        "it would pass a change to {}",
                        pbps_model::escape::Escaped(&cs.changes[c].change.subject())
                    ),
                ));
            }
            // The parent's exclusion that cannot follow the own it could take, which the plan
            // removes: the removal rests on something the parent's add precedes.
            if let Some(&(j, k)) = removals
                .iter()
                .find(|(j, k)| members.contains(j) && members.contains(k))
            {
                let (name, parent) = named(k);
                let (own, partition) = named(j);
                return Err(format!(
                    "the exclusion `{name}` on {parent} could take {partition}'s `{own}` as its \
                     copy, which this plan drops or replaces, and its add cannot follow that \
                     removal: the removal waits for a change the add must precede; make them in \
                     separate plans"
                ));
            }
            // The parent's index rests on a partition's it could take.
            return Err(adoptions
                .iter()
                .find(|(k, j)| members.contains(k) && members.contains(j))
                .map_or_else(
                    || {
                        "the partitioned parents' new indexes and their partitions' admit no \
                         order in which each parent's is built ahead of the partition indexes \
                         it could take; make them in separate plans"
                            .to_owned()
                    },
                    |&(k, j)| {
                        refused(
                            k,
                            format!(
                                "it rests on {}, which it could take",
                                pbps_model::escape::Escaped(&cs.changes[j].change.subject())
                            ),
                        )
                    },
                ));
        }
        Err(refusal) => return Err(refusal.describe(cs)),
    };
    *cs = settled.changes;
    Ok(())
}

/// A partition's drop or detach after the row changes that may stop
/// referencing it (#1553, DEC-1553.1).
///
/// The engine refuses to detach a partition while a row references one of
/// its rows through a foreign key to its parent, and the drop detaches it
/// first. The differ puts both in class 6, ahead of the row updates and
/// deletes of classes 11 and 12, so a revision that deletes or repoints the
/// referencing rows and drops the partition was refused: by the pre-flight,
/// and by the engine in that order too. An edge from each update or delete
/// of a table with a foreign key to the parent puts the drop after them, and
/// `settle` sinks it there and moves nothing else.
///
/// Which rows stop referencing the partition is their content, not the
/// change's kind, so every update and delete of such a table is waited for:
/// one that leaves its reference in place is counted by the pre-flight
/// either way.
///
/// Only where the drop passes nothing that may need it done first
/// ([`passable_by_a_leaving_partition`]). A partition created or attached
/// over its range, a name it frees taken again, a row written into its
/// parent: any of them in the stretch keeps the class order, and the
/// pre-flight refuses the referencing rows by name, as before.
pub fn after_the_rows_that_leave(cs: &mut PlanningPlan, declared: &Schema) -> Result<(), String> {
    let referencing = |parent: &TableName| -> BTreeSet<&TableName> {
        declared
            .tables
            .iter()
            .filter(|(_, t)| {
                t.foreign_keys
                    .values()
                    .any(|key| key.references_table == *parent)
            })
            .map(|(name, _)| name)
            .collect()
    };
    let mut schedule = Schedule::new(cs.changes.len());
    let mut held = false;
    for (d, p) in cs.changes.iter().enumerate() {
        let (partition, parent) = if let Change::Table(TableChange::DropTable {
            name,
            detach_from: Some(parent),
            ..
        })
        | Change::Partition(PartitionChange::DetachPartition {
            table: name,
            parent,
            ..
        }) = &p.change
        {
            (name, parent)
        } else {
            continue;
        };
        let from = referencing(parent);
        let leaving: Vec<usize> = (d + 1..cs.changes.len())
            .filter(|&k| {
                matches!(
                    &cs.changes[k].change,
                    Change::Row(RowChange::UpdateRow { table, .. }) | Change::Row(RowChange::DeleteRow { table, .. })
                        if from.contains(table)
                )
            })
            .collect();
        let Some(&last) = leaving.last() else {
            continue;
        };
        if !cs.changes[d + 1..last]
            .iter()
            .all(|q| passable_by_a_leaving_partition(&q.change, partition, parent))
        {
            continue;
        }
        for k in leaving {
            schedule.edge(k, d, Source::Effect, OrderReason::Data);
        }
        held = true;
    }
    if !held {
        return Ok(());
    }
    let settled = schedule
        .settle(cs.clone())
        .map_err(|refusal| refusal.describe(cs))?;
    *cs = settled.changes;
    Ok(())
}

/// Whether a partition's drop or detach may be carried past `c`
/// ([`after_the_rows_that_leave`]): a change that neither needs it done nor
/// is undone by it. A row deleted anywhere, a row written or a column changed
/// in a table other than its parent and itself, and another table's drop. A
/// row written into the parent may land in its range, a create or an attach
/// may take its range or a name it frees, and a numbering source names a
/// sequence: none of them is passed.
#[allow(clippy::wildcard_enum_match_arm)]
fn passable_by_a_leaving_partition(c: &Change, partition: &TableName, parent: &TableName) -> bool {
    let other = |table: &TableName| table != partition && table != parent;
    match c {
        Change::Row(RowChange::DeleteRow { .. }) => true,
        Change::Row(RowChange::InsertRow { table, .. })
        | Change::Row(RowChange::UpdateRow { table, .. })
        | Change::Column(ColumnChange::AddColumn { table, .. })
        | Change::TableProperty(TablePropertyChange::SetStorageParameters { table, .. }) => {
            other(table)
        }
        Change::Table(TableChange::DropTable { name, .. })
        | Change::Table(TableChange::EditStoredTypes { name, .. }) => other(name),
        Change::Column(ColumnChange::AlterColumnType { column, .. })
        | Change::Column(ColumnChange::AlterColumnNullability { column, .. })
        | Change::Column(ColumnChange::AlterColumnDefault { column, .. })
        | Change::Column(ColumnChange::AlterColumnExpression { column, .. })
        | Change::Column(ColumnChange::SetColumnDeprecated { column, .. }) => other(&column.table),
        _ => false,
    }
}

/// Whether `later` must stay after `earlier`, among the changes
/// [`before_its_partitions_indexes`] may move: a literal in its text that
/// may name a relation `earlier` brings ([`relation_literal`]), a foreign
/// key on a key or unique index `earlier` adds to the table it references,
/// a replica identity on an index `earlier` adds, or a change on its own
/// table taking a name a drop there may free. Read wide, not exact: a
/// dependency imagined moves a change that could have stayed, one missed
/// breaks the plan. These are the edges a partition's index that sinks
/// carries what rests on it with (DEC-1967.2).
fn rests_on(later: &Change, earlier: &Change, dialect: &dyn Dialect) -> bool {
    let brought = relations_brought(earlier);
    if !brought.is_empty() {
        let names: Vec<String> = expressions_set(later)
            .into_iter()
            .flat_map(|(_, _, text)| dialect.lexicon().string_literals(&text))
            .filter_map(|l| relation_literal(&l).map(|(_, name)| name))
            .collect();
        if names.iter().any(|name| {
            brought.iter().any(|(_, b)| match b {
                Brought::Named(r) => r.name == *name,
                // The engine chooses the name: any may be it.
                Brought::Key(_) => true,
            })
        }) {
            return true;
        }
    }
    if let Change::Constraint(ConstraintChange::AddForeignKey { constraint, .. }) = later
        && let Change::Constraint(ConstraintChange::AddUnique { table, .. })
        | Change::Constraint(ConstraintChange::SetPrimaryKey { table, .. })
        | Change::Index(IndexChange::AddIndex { table, .. }) = earlier
        && *table == constraint.references_table
    {
        return true;
    }
    if let Change::TableProperty(TablePropertyChange::SetReplicaIdentity {
        table,
        to: Some(pbps_model::ReplicaIdentity::Index(index)),
        ..
    }) = later
        && let Change::Index(IndexChange::AddIndex {
            table: on, name, ..
        }) = earlier
        && on == table
        && name == index
    {
        return true;
    }
    fn takes_a_name(c: &Change) -> Option<&TableName> {
        if let Change::Index(IndexChange::AddIndex { table, .. })
        | Change::Constraint(ConstraintChange::AddUnique { table, .. })
        | Change::Constraint(ConstraintChange::SetPrimaryKey { table, .. })
        | Change::Constraint(ConstraintChange::AddCheck { table, .. })
        | Change::Constraint(ConstraintChange::AddForeignKey { table, .. }) = c
        {
            Some(table)
        } else {
            None
        }
    }
    fn frees_a_name(c: &Change) -> Option<&TableName> {
        if let Change::Index(IndexChange::DropIndex { table, .. })
        | Change::Constraint(ConstraintChange::DropUnique { table, .. })
        | Change::Constraint(ConstraintChange::SetPrimaryKey { table, .. })
        | Change::Constraint(ConstraintChange::DropCheck { table, .. })
        | Change::Constraint(ConstraintChange::DropForeignKey { table, .. }) = c
        {
            Some(table)
        } else {
            None
        }
    }
    takes_a_name(later).is_some_and(|t| frees_a_name(earlier) == Some(t))
}

pub fn after_their_parents_defaults(
    cs: &mut PlanningPlan,
    declared: &Schema,
    ids: &[&IdsFile],
    dialect: &dyn Dialect,
) -> Result<usize, String> {
    let before = cs.changes.len();
    let rule = crate::order::parent_defaults::ParentDefaults {
        declared,
        ids,
        dialect,
    };
    crate::order::expand::expand(cs.clone(), &rule, crate::order::expand::FACTOR).map(|expanded| {
        *cs = expanded.changes;
        cs.changes.len() - before
    })
}

/// Takes the plan's `PUBLIC` decisions out, so that the passes below reorder
/// modules and what may need them without them (#687).
///
/// Each decision sorts directly after its routine's `CREATE` (DEC-687.1), in
/// the very stretch [`after_their_functions`] and [`weave`] reorder. There it
/// is one more change those passes must not overtake, and it chained a
/// routine's create to another routine's revoke: a cycle where none exists.
/// A decision depends only on its routine existing, so it is set aside and
/// put back by [`settle_public_execution`] once the order is final.
fn take_public_execution(cs: &mut PlanningPlan) -> crate::order::PublicDecisions {
    crate::order::take_public_execution(cs)
}

/// Puts each `PUBLIC` decision back directly after the last `CREATE` or
/// `ALTER` of its routine, which is where DEC-687.1 orders it. A decision
/// on a routine this plan does not create or rebuild goes ahead of the roles
/// and grants, where its class leaves it.
fn settle_public_execution(cs: &mut PlanningPlan, decisions: crate::order::PublicDecisions) {
    crate::order::settle_public_execution(cs, decisions)
}

/// Moves what this plan adds that may call a function it creates or rebuilds
/// to after that function's create (#942, DEC-942.1, DEC-1364.1). Returns how
/// many changes moved, or why no order performs the plan.
///
/// [`weave`] reads the catalog, where an addition this plan makes does not
/// exist yet, so it never sees one. The differ puts a check or an index in
/// class 13 and a default in class 9, ahead of every module in class 14, which
/// everywhere else is right: a view needs its table's columns, and nothing a
/// module holds needs a constraint. With a function rebuilt, it is exactly
/// wrong: the check is created against the old function, and the rebuild's
/// `DROP FUNCTION` is refused because of it. With a function new to the
/// database, it names one not there yet, and the check is refused itself.
///
/// Which function an expression calls is not known without parsing it, and
/// the planner does not parse expressions (DECISIONS 174). It is read the way
/// `creation_order_with` reads a module's definition (DECISIONS 315): every
/// name the text could call, by the engine's lexer, is taken as a call
/// ([`calls_one_of`]). An addition whose text names a function the plan
/// creates or rebuilds waits for the last function the plan creates by a
/// `Lexical` edge, and `settle` runs it right after that create, in the order
/// it had (DEC-1967.1). That is a check, an index with a filter or an expression key
/// (an index's other columns are names), a default being set, and a changed
/// generation expression. An addition whose text names none stays where the
/// differ put it. A unique index with no expression stays too, since a
/// foreign key in its class may rest on it.
///
/// One default does not move: a default a row this plan writes takes, an
/// insert that omits the column or an update that sets it back to its
/// default (#1030). Row writes come before the modules, and such a row would
/// take the old default instead of the declared one. A write that spells the
/// column, or touches only others, takes nothing from it. Leaving it in
/// place means a default that calls the rebuilt function still meets the
/// `DROP` there, and the apply fails and rolls back. That is loud, where
/// moving it would record rows the declarations did not ask for.
///
/// A column added with a default or a generation expression that names a
/// function the plan creates or rebuilds is placed by [`after_their_functions`].
#[allow(clippy::wildcard_enum_match_arm)]
pub fn after_the_rebuilds(
    cs: &mut PlanningPlan,
    released: &BTreeSet<ColumnRef>,
    deps: &ModuleDeps,
    declared: &pbps_model::Schema,
    mut schedule: Schedule,
    dialect: &dyn Dialect,
) -> Result<usize, String> {
    let has_handovers = !schedule.constraints().is_empty();
    // A partition delayed past its trigger's release must take its readers
    // with it. Preserve the same structural/lexical needs the existing
    // function ordering uses across each affected stretch. In particular,
    // a row still precedes the module changes, so carrying that row is a
    // named cycle rather than silently running it under a new trigger.
    let arrivals: Vec<_> = schedule
        .constraints()
        .iter()
        .filter_map(|edge| {
            (edge.after < edge.before
                && matches!(
                    cs.changes[edge.after].change,
                    Change::Table(TableChange::CreateTable { .. })
                        | Change::Partition(PartitionChange::AttachPartition { .. })
                ))
            .then_some((edge.after, edge.before))
        })
        .collect();
    let partitions = Partitions::of(declared);
    for (first, last) in arrivals {
        for later in first + 1..=last {
            for earlier in first..later {
                let parent = match &cs.changes[earlier].change {
                    Change::Table(TableChange::CreateTable { table, .. }) => {
                        table.partition_of.as_ref().map(|of| &of.parent)
                    }
                    Change::Partition(PartitionChange::AttachPartition { parent, .. }) => {
                        Some(parent)
                    }
                    _ => None,
                };
                // Rows written through the parent may route into the new
                // partition even though they do not spell its name.
                let parent_rows = match &cs.changes[later].change {
                    Change::Row(RowChange::InsertRow { table, .. })
                    | Change::Row(RowChange::UpdateRow { table, .. })
                    | Change::Row(RowChange::DeleteRow { table, .. }) => Some(table) == parent,
                    _ => false,
                };
                if parent_rows
                    || needs(
                        &cs.changes[later].change,
                        &cs.changes[earlier].change,
                        deps,
                        &partitions,
                        dialect,
                    )
                {
                    schedule.edge(earlier, later, Source::Effect, OrderReason::Structural);
                }
            }
        }
    }
    let last = last_function_create(cs);
    if last.is_none() && !has_handovers {
        if cs.annotations.as_ref().is_some_and(|a| a.extended) {
            crate::order::generated::settle(cs, declared, deps, dialect)?;
        }
        return Ok(0);
    }
    let last = last.unwrap_or(0);
    let taken = defaults_taken_by_rows(cs);
    let functions = function_creates(cs);
    let calls = |text: &str| calls_one_of(text, &functions, dialect);
    let recomputed: BTreeSet<&ColumnRef> = cs.changes[..last]
        .iter()
        .filter_map(|p| match &p.change {
            Change::Column(ColumnChange::AlterColumnExpression { column, to, .. })
                if !released.contains(column) && calls(to) =>
            {
                Some(column)
            }
            _ => None,
        })
        .collect();
    let mut moves: Vec<bool> = cs.changes[..last]
        .iter()
        .map(|p| match &p.change {
            Change::Constraint(ConstraintChange::AddCheck { constraint, .. }) => {
                calls(&constraint.expression)
            }
            Change::Column(ColumnChange::AlterColumnDefault {
                column,
                to: Some(to),
                ..
            }) => !taken.contains(column) && calls(to),
            // A partition's, its own or its parent's taken back (#1588). A
            // row written through its parent takes the parent's default, not
            // the partition's (DEC-1578.1), so none is taken ahead of it.
            Change::Partition(PartitionChange::SetPartitionDefault { to, fallback, .. }) => to
                .as_ref()
                .or(fallback.as_ref())
                .is_some_and(|text| calls(text)),
            // A generation expression binds the functions it calls exactly
            // as a default does (DEC-1168.1). No row writes a generated
            // column, so none is taken ahead of it.
            // One that releases a generated column from a module the plan
            // drops stays ahead of that drop, which `weave` put after it.
            Change::Column(ColumnChange::AlterColumnExpression { column, .. }) => {
                recomputed.contains(column)
            }
            // What validates a recomputed column's values stays behind its new
            // expression, which the order kept among the moved preserves: a
            // `NOT NULL`, and a key over it on either side of a foreign key.
            // Left here, it would judge the values the old expression stored.
            Change::Column(ColumnChange::AlterColumnNullability {
                column,
                to_nullable: false,
                ..
            }) => recomputed.contains(column),
            Change::Index(IndexChange::AddIndex { table, index, .. }) => {
                (index.holds_expression() && calls(&index_text(index)))
                    || index.column_keys().is_some_and(|keys| {
                        keys.iter().any(|k| recomputed.contains(&table.column(k)))
                    })
            }
            Change::Constraint(ConstraintChange::SetExclusion {
                table, to: Some(x), ..
            }) => {
                calls(&x.expression_texts().collect::<Vec<_>>().join(" , "))
                    || x.key_columns().is_some_and(|keys| {
                        keys.iter().any(|k| recomputed.contains(&table.column(k)))
                    })
            }
            Change::Constraint(ConstraintChange::AddUnique {
                table, constraint, ..
            }) => constraint
                .columns
                .iter()
                .any(|c| recomputed.contains(&table.column(c))),
            Change::Constraint(ConstraintChange::SetPrimaryKey {
                table,
                to: Some(pk),
                ..
            }) => pk
                .columns
                .iter()
                .any(|c| recomputed.contains(&table.column(c))),
            Change::Constraint(ConstraintChange::AddForeignKey {
                table, constraint, ..
            }) => {
                constraint
                    .columns
                    .iter()
                    .any(|c| recomputed.contains(&table.column(c)))
                    || constraint
                        .references_columns
                        .iter()
                        .any(|c| recomputed.contains(&constraint.references_table.column(c)))
            }
            _ => false,
        })
        .collect();
    // New-table creation parts carry their own function and data edges.
    // The older last-function barrier must not move them independently.
    for (p, moves) in cs.changes[..last].iter().zip(&mut moves) {
        if crate::order::generated::is_part(p) {
            *moves = false;
        }
    }
    // Each addition that moves waits for the last function create, a
    // `Lexical` edge (#1967, DEC-1967.1): its text names a function the plan
    // creates or rebuilds, or it validates a column such text recomputes.
    // `settle` puts them right after that create, in the order they had,
    // ahead of what followed it. The barrier is the last create, not the
    // functions each names: a function may call another the plan creates
    // after it, a moved addition may rest on another, and a validator follows
    // the recomputation it judges only through the order they keep.
    for (i, _) in moves.iter().enumerate().filter(|(_, m)| **m) {
        schedule.edge(last, i, Source::Inferred, OrderReason::Structural);
    }
    let count = moves.iter().filter(|m| **m).count();
    // An extended annotation makes the contract compute the creation facts
    // (DEC-2469.10), and a cycle it refuses must name its members, so the
    // steps are described by their subjects. Any other plan keeps the older
    // text, in which a step prints as `#n`, so its bytes do not change.
    let named = has_handovers || cs.annotations.is_some();
    let settled = schedule.settle(cs.clone()).map_err(|refusal| {
        if named {
            refusal.describe(cs)
        } else {
            refusal.to_string()
        }
    })?;
    let count = if has_handovers {
        crate::order::schedule::moved(&settled.sequence)
    } else {
        count
    };
    *cs = settled.changes;
    let held = after_their_functions(cs, deps, &Partitions::of(declared), dialect)?;
    crate::order::generated::settle(cs, declared, deps, dialect)?;
    Ok(count + held)
}

/// A create that moves rows out of a DEFAULT partition (#1547) is never held
/// behind a function, as [`after_their_functions`] holds a create whose own
/// default calls one the plan creates later: what must follow the move — a
/// tightening of the DEFAULT, a key into the tree, a trigger on it, a row
/// write — would be let past it, and each was found one at a time (#1763
/// review). Its own default is set instead by a `SetPartitionDefault` after
/// the last function the text may call. The move inserts every column of
/// the rows it takes, so it never evaluates the default; only rows inserted
/// after the plan do, and by then it is set.
///
/// Nor is it held with a column the parent adds behind a function (the
/// column's own default or expression calls it): its own default and NOT
/// NULL on that column are split off into changes that follow the column.
/// An own index or check naming the column cannot be, and
/// [`after_their_functions`] refuses that plan by name.
///
/// Run before [`after_the_rebuilds`], which holds what calls a function. The
/// create and what is split off it carry the dialect's risks recomputed: a
/// NOT NULL the create no longer sets is a risk of the change that does.
fn split_moving_defaults(cs: &mut PlanningPlan, declared: &Schema, dialect: &dyn Dialect) {
    let functions = function_creates(cs);
    crate::order::split_moving_defaults(cs, declared, dialect, &functions);
}

/// Places a column this plan adds whose default or generation expression
/// names a function the plan creates or rebuilds after that function's
/// create, and whatever may need the column after the column (DEC-1364.1).
/// New tables normally use creation parts (DEC-1503.1). Only a suffix
/// partition key, a generation reading a later column, or a called function
/// naming the table or its types reaches this hold
/// without a known PostgreSQL 17+ expression-replacement capability; those
/// tables keep DEC-1274.2's whole-table order. Returns how many it placed,
/// or why no order performs them.
///
/// The column cannot simply follow the last create, as a check does: a
/// module the plan creates may read it, and measured on 18.6 the engine
/// resolves a SQL body's columns at `CREATE FUNCTION`, `BEGIN ATOMIC` or not,
/// and expands a view's or an atomic body's `*` there. So the stretch from the
/// column to the last function create is ordered again, keeping the plan's
/// order wherever nothing says otherwise: a stable topological order in which
/// the column waits for the creates its text names, and every later change
/// that [`needs`] an earlier one keeps following it. Only what may not need
/// the column is let past it.
///
/// A column that a function it calls may read, directly or through what that
/// function needs, closes a cycle no order performs: the engine refuses
/// either create first. So does a row the plan writes into the column, since
/// rows are written before the modules, where a trigger the plan creates
/// cannot fire on them. Such a plan is refused, naming the column and the
/// functions, with the two-plan remedy.
#[allow(clippy::wildcard_enum_match_arm)]
pub fn after_their_functions(
    cs: &mut PlanningPlan,
    deps: &ModuleDeps,
    partitions: &Partitions,
    dialect: &dyn Dialect,
) -> Result<usize, String> {
    function_edges(cs, deps, partitions, dialect)
}

#[allow(clippy::wildcard_enum_match_arm)]
fn function_edges(
    cs: &mut PlanningPlan,
    deps: &ModuleDeps,
    partitions: &Partitions,
    dialect: &dyn Dialect,
) -> Result<usize, String> {
    let functions = function_creates(cs);
    let Some(last) = functions.iter().map(|(_, at)| *at).max() else {
        return Ok(0);
    };
    // Each such column, with the creates after it that its text names.
    let mut waits: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for (i, p) in cs.changes[..last].iter().enumerate() {
        // These columns belong to a new table's expansion, whose effects
        // and explicit edges permit its functions to precede the seed rows.
        if crate::order::generated::is_part(p) {
            continue;
        }
        // Unsplittable shapes keep their generation in CREATE
        // when expression replacement is unavailable (DEC-1503.1), so the
        // whole table waits. So does a new partition's own default (#1578),
        // which has no column of its own to split into an
        // `AlterColumnDefault`; one beside a DEFAULT, whose create moves
        // rows, had its default split off already (`split_moving_defaults`).
        let texts: Vec<&str> = match &p.change {
            Change::Column(ColumnChange::AddColumn { column, .. }) => {
                column_expression(column).into_iter().collect()
            }
            Change::Table(TableChange::CreateTable { table, .. }) => table
                .columns
                .values()
                .filter_map(|c| match &c.value_source {
                    ValueSource::Generated(generated) => Some(generated.expression.as_str()),
                    ValueSource::None
                    | ValueSource::Default(_)
                    | ValueSource::Identity(_)
                    | ValueSource::Sequence(_) => None,
                })
                .chain(
                    table
                        .partition_of
                        .iter()
                        .flat_map(|of| of.columns.values())
                        .filter_map(|c| c.default.as_deref()),
                )
                .collect(),
            _ => Vec::new(),
        };
        let named: Vec<usize> = functions
            .iter()
            .filter(|(name, at)| {
                *at > i
                    && texts
                        .iter()
                        .any(|text| dialect.generation_may_call(text, name))
            })
            .map(|(_, at)| *at)
            .collect();
        if !named.is_empty() {
            waits.insert(i, named);
        }
    }
    let Some(&start) = waits.keys().next() else {
        return Ok(0);
    };
    let window: Vec<&Change> = cs.changes[start..=last].iter().map(|p| &p.change).collect();
    let n = window.len();
    // What may be held back: the columns, and whatever may need one of them
    // or something already held back. Only these can change places. The rest
    // keep their order among themselves, so `needs` is asked only of pairs
    // with one side here: a schema of many modules is not lexed pair by pair.
    let mut held: BTreeSet<usize> = waits.keys().map(|at| at - start).collect();
    for i in 0..n {
        if !held.contains(&i)
            && held
                .range(..i)
                .any(|&j| needs(window[i], window[j], deps, partitions, dialect))
        {
            held.insert(i);
        }
    }
    // A create that moves rows is never held (`split_moving_defaults`):
    // what must follow the move would be let past it. One still held names a
    // column the parent adds behind a function in an own index or check,
    // which cannot be split off.
    if let Some(Change::Table(TableChange::CreateTable {
        name,
        beside_default: Some(default),
        ..
    })) = held.iter().map(|&i| window[i]).find(|c| {
        matches!(
            c,
            Change::Table(TableChange::CreateTable {
                beside_default: Some(_),
                ..
            })
        )
    }) {
        return Err(format!(
            "{name} is made beside the DEFAULT partition {default} and takes its rows, but an \
             index or check of its own names a column this plan adds after a function the \
             column calls, so the move would have to wait for that function and let past it \
             what must follow the move. Add the column in one plan and the partition in the next.",
            name = name.shown(),
            default = default.shown()
        ));
    }
    let mut schedule = crate::order::Schedule::new(cs.changes.len());
    let operations = pbps_model::operation::Operations::of_plan(&cs.changes);
    let explicit = crate::order::annotations::legacy(operations.as_slice(), deps);
    let declared: BTreeSet<_> = explicit.iter().map(|e| (e.before, e.after)).collect();
    for edge in explicit {
        schedule.edge(edge.before, edge.after, edge.source, edge.reason);
    }
    let typed_creations: Vec<_> = window
        .iter()
        .map(|change| TypedCreation::of(change))
        .collect();
    for i in 0..n {
        let earlier: Vec<_> = if held.contains(&i) {
            (0..i).collect()
        } else {
            held.range(..i).copied().collect()
        };
        for j in earlier {
            if needs(window[i], window[j], deps, partitions, dialect) {
                let explicit = declared.contains(&(start + j, start + i));
                schedule.edge(
                    start + j,
                    start + i,
                    if explicit {
                        Source::Annotation
                    } else if inferred_need(window[i], window[j], &typed_creations[i]) {
                        Source::Inferred
                    } else {
                        Source::Lexical
                    },
                    OrderReason::Structural,
                );
            }
        }
    }
    for (at, named) in &waits {
        for &create in named {
            schedule.edge(create, *at, Source::Inferred, OrderReason::Structural);
        }
    }

    // Sink emits the steps that wait for nothing in their base order, so the
    // free steps keep it without a chain; a held step follows what it waits for.
    let settled = schedule.settle(cs.clone()).map_err(|refusal| {
        match &refusal {
            // A cycle through a waiting column is the one this pass explains.
            // Without a chain through the free steps, a cycle of declared
            // edges among them alone is named as the schedule names it.
            crate::order::Refusal::Cycle {
                members, waiting, ..
            } if waits.keys().any(|at| members.contains(at)) => {
                let done: Vec<bool> = (start..=last).map(|at| !waiting.contains(&at)).collect();
                cycle(cs, start, &waits, &done, &window, deps, partitions, dialect)
            }
            _ => refusal.describe(cs),
        }
    })?;
    *cs = settled.changes;
    Ok(waits.len())
}

/// Why [`after_their_functions`] found no order: the first column it could
/// not place, the functions it calls, and what may need the column.
#[allow(clippy::wildcard_enum_match_arm)]
// Keep the original diagnostic inputs together with the engine lexical question.
#[allow(clippy::too_many_arguments)]
fn cycle(
    cs: &ChangeSet,
    start: usize,
    waits: &BTreeMap<usize, Vec<usize>>,
    done: &[bool],
    window: &[&Change],
    deps: &ModuleDeps,
    partitions: &Partitions,
    dialect: &dyn Dialect,
) -> String {
    let Some((&at, named)) = waits.iter().find(|(at, _)| !done[**at - start]) else {
        return "a column this plan adds cannot be ordered against the functions it calls; \
                this is a bug in pbps, please report it"
            .into();
    };
    let column = match &cs.changes[at].change {
        Change::Column(ColumnChange::AddColumn { table, name, .. }) => {
            format!("{table}.{name}", table = table.shown(), name = name.shown(),)
        }
        Change::Table(TableChange::CreateTable { name, table, .. }) => table
            .columns
            .iter()
            .find(|(_, c)| match c.value_source {
                ValueSource::Generated(_) => true,
                ValueSource::None
                | ValueSource::Default(_)
                | ValueSource::Identity(_)
                | ValueSource::Sequence(_) => false,
            })
            .map_or_else(
                || name.shown().to_string(),
                |(column, _)| {
                    format!(
                        "{name}.{column}",
                        name = name.shown(),
                        column = column.shown(),
                    )
                },
            ),
        other => format!("{other:?}"),
    };
    let module = |i: usize| {
        cs.changes[i]
            .change
            .module_id()
            .map(|id| format!("`{id}`", id = id.shown()))
    };
    let functions: Vec<String> = named.iter().filter_map(|&i| module(i)).collect();
    let blockers: Vec<String> = (0..window.len())
        .filter(|&i| {
            !done[i]
                && start + i != at
                && needs(window[i], window[at - start], deps, partitions, dialect)
        })
        .filter_map(|i| match window[i] {
            Change::Row(RowChange::InsertRow { table, .. })
            | Change::Row(RowChange::UpdateRow { table, .. }) => Some(format!(
                "a row this plan writes into `{table}`",
                table = table.shown()
            )),
            _ => module(start + i),
        })
        .collect();
    let blockers = if blockers.is_empty() {
        "something those functions need".to_owned()
    } else {
        blockers.join(", ")
    };
    let (them, their) = if functions.len() == 1 {
        ("it", "its")
    } else {
        ("them", "their")
    };
    let functions = functions.join(", ");
    format!(
        "the column `{column}` this plan adds calls {functions}, which the plan creates or \
         rebuilds, so it has to be added after {them}. But {blockers} may need the column, so \
         has to come after it, and {them} cannot be created before that. No order performs \
         both. Split it into two plans: create {functions} in a plan of {their} own first, or \
         add the column without the call first and give it the call in a second plan"
    )
}

// Index typed creation fields once per operation, not once per candidate
// provider in the function window. These facts must remain hard.
#[derive(Default)]
struct TypedCreation<'a> {
    tables: BTreeSet<&'a TableName>,
    row_types: BTreeSet<&'a str>,
}
impl<'a> TypedCreation<'a> {
    fn of(change: &'a Change) -> Self {
        if let Change::Table(TableChange::CreateTable { table, .. }) = change {
            Self {
                tables: table
                    .foreign_keys
                    .values()
                    .map(|key| &key.references_table)
                    .chain(table.partition_of.iter().map(|of| &of.parent))
                    .collect(),
                row_types: table
                    .columns
                    .values()
                    .map(|column| column.ty.base.as_str())
                    .collect(),
            }
        } else {
            Self::default()
        }
    }
}

// Provenance of the text/conservative branches of `needs`. Typed column,
// row, containment and foreign-key fields remain stated constraints.
#[allow(clippy::wildcard_enum_match_arm)]
fn inferred_need(later: &Change, earlier: &Change, typed: &TypedCreation<'_>) -> bool {
    match (earlier, later) {
        (
            Change::Module(ModuleChange::CreateModule { id: provider, .. })
            | Change::Module(ModuleChange::AlterModule { id: provider, .. }),
            Change::Module(ModuleChange::CreateModule { id: owner, .. })
            | Change::Module(ModuleChange::AlterModule { id: owner, .. }),
        ) => {
            !(owner.attached_to().is_some()
                && owner.attached_to() == provider.referenced_name().as_ref())
                && !(owner.referenced_name().is_some()
                    && owner.referenced_name() == provider.referenced_name())
        }
        (
            Change::Module(ModuleChange::CreateModule { .. })
            | Change::Module(ModuleChange::AlterModule { .. }),
            _,
        ) => true,
        (
            Change::Column(ColumnChange::AddColumn { .. }),
            Change::Module(ModuleChange::CreateModule { .. })
            | Change::Module(ModuleChange::AlterModule { .. }),
        ) => true,
        (
            Change::Table(TableChange::CreateTable { name, .. }),
            Change::Table(TableChange::CreateTable { .. }),
        ) => {
            !typed.tables.contains(name)
                && !typed.row_types.contains(name.name.as_str())
                && !typed.row_types.contains(name.raw().to_string().as_str())
        }
        (
            Change::Row(RowChange::InsertRow { .. })
            | Change::Row(RowChange::UpdateRow { .. })
            | Change::Row(RowChange::DeleteRow { .. }),
            _,
        ) => false,
        (
            _,
            Change::Module(ModuleChange::CreateModule { .. })
            | Change::Module(ModuleChange::AlterModule { .. }),
        ) => true,
        _ => false,
    }
}

/// Whether `later` may need `earlier`, a change ahead of it in the plan, to
/// have run first: what [`after_their_functions`] may not reorder. Anything
/// not shown independent here is held in order.
///
/// - A column added: a module that may read it ([`reads_column`]), a row that
///   writes it or takes its default, and another change of its table that
///   names it. A module drop and a row delete never need a new column. A
///   partitioned table's column is each partition's too, so a module or a
///   row of one of its partitions counts as one of the table's.
/// - A module created: a module that names it, in code or in a literal an
///   OID-alias type may read (`may_call`), is attached to it, shares
///   its name (overloads are ordered by `depends_on:` alone, DECISIONS 212) or
///   declares it in `depends_on:`.
/// - Any other change of a table: a module that names the table, and a change
///   of the same table or one referencing it.
/// - A row write: everything after it. A trigger the plan creates must not
///   fire on a row the plan writes before the modules.
#[allow(clippy::wildcard_enum_match_arm)]
fn needs(
    later: &Change,
    earlier: &Change,
    deps: &ModuleDeps,
    partitions: &Partitions,
    dialect: &dyn Dialect,
) -> bool {
    match earlier {
        Change::Column(ColumnChange::AddColumn { table, name, .. }) => match later {
            Change::Module(ModuleChange::CreateModule { id, module })
            | Change::Module(ModuleChange::AlterModule { id, module, .. }) => partitions
                .holding(table)
                .any(|t| reads_column(id, &module.definition, t, name.raw(), dialect)),
            Change::Module(ModuleChange::DropModule { .. })
            | Change::Row(RowChange::DeleteRow { .. }) => false,
            Change::Row(RowChange::InsertRow {
                table: t,
                row,
                defaults,
                ..
            }) => {
                partitions.holding(table).any(|p| p == t)
                    && (row.get(name.raw()).is_some() || defaults.contains_key(name))
            }
            Change::Row(RowChange::UpdateRow {
                table: t,
                columns,
                unchanged,
                ..
            }) => {
                partitions.holding(table).any(|p| p == t)
                    && (columns.contains_key(name) || unchanged.contains_key(name))
            }
            other => names_column(other, table, name.raw(), partitions, dialect),
        },
        Change::Module(ModuleChange::CreateModule { id: before, .. })
        | Change::Module(ModuleChange::AlterModule { id: before, .. }) => match later {
            Change::Module(ModuleChange::CreateModule { id, module })
            | Change::Module(ModuleChange::AlterModule { id, module, .. }) => {
                let named = before
                    .referenced_name()
                    .is_some_and(|n| dialect.generation_may_call(&module.definition, &n.name));
                let attached = id.attached_to().is_some()
                    && id.attached_to() == before.referenced_name().as_ref();
                let sibling = id.referenced_name().is_some()
                    && id.referenced_name() == before.referenced_name();
                let declared = deps.get(id).is_some_and(|d| d.contains(before));
                named || attached || sibling || declared
            }
            _ => true,
        },
        Change::Row(RowChange::InsertRow { .. })
        | Change::Row(RowChange::UpdateRow { .. })
        | Change::Row(RowChange::DeleteRow { .. }) => true,
        // Two new tables are independent unless the later one names the
        // earlier: a table held back for its generation expression must not
        // drag every later new table behind it, or a function that reads one
        // of those closes a cycle no order has (#1303 review).
        Change::Table(TableChange::CreateTable { name: made, .. })
            if matches!(later, Change::Table(TableChange::CreateTable { .. })) =>
        {
            matches!(later, Change::Table(TableChange::CreateTable { table, .. }) if names_new_table(table, made, dialect))
        }
        other => match (later, other.table()) {
            (
                Change::Module(ModuleChange::CreateModule { id, module })
                | Change::Module(ModuleChange::AlterModule { id, module, .. }),
                Some(t),
            ) => names_table(id, &module.definition, t, dialect),
            (later, Some(t)) => touches(later, t),
            _ => true,
        },
    }
}

/// Whether a new table's definition may name another new table `made`: a
/// column of its row type, a foreign key to it, or an expression whose text
/// may name it, read by the engine's lexer as a module's is. A string
/// literal counts too: an OID-alias literal such as `'app.a'::regclass` is
/// resolved as the default or check is installed (measured on 16 and 18),
/// as `may_call` reads a function's (DEC-1364.1).
fn names_new_table(table: &pbps_model::Table, made: &TableName, dialect: &dyn Dialect) -> bool {
    let named = |text: &str| dialect.generation_names_table(text, made);
    let typed = |base: &str| base == made.name || base == made.raw().to_string();
    table.columns.values().any(|column| {
        typed(&column.ty.base)
            || match &column.value_source {
                ValueSource::Default(default) => named(default),
                ValueSource::Generated(generated) => named(&generated.expression),
                ValueSource::None | ValueSource::Identity(_) | ValueSource::Sequence(_) => false,
            }
    }) || table
        .foreign_keys
        .values()
        .any(|key| &key.references_table == made)
        || table.checks.values().any(|check| named(&check.expression))
        // A partition's own default, as a column's (#1578).
        || table
            .partition_of
            .iter()
            .flat_map(|of| of.columns.values())
            .any(|own| own.default.as_deref().is_some_and(named))
        // A partition names its parent, which its `CREATE … PARTITION OF`
        // needs standing: a held parent takes its partitions with it (#1586).
        || table
            .partition_of
            .as_ref()
            .is_some_and(|of| &of.parent == made)
        || table.indexes.values().any(|index| {
            index.filter.as_deref().is_some_and(named)
                || index.columns.iter().any(|column| {
                    matches!(&column.key, pbps_model::IndexKey::Expression(text) if named(text))
                })
        })
}

/// Whether a module may read column `column` of `table`: its definition names
/// the column or the table. A module naming the table may take its whole
/// column shape without naming a column, in more spellings than a list could
/// hold: measured on 18.6, a view's or an atomic body's `*`, a `NATURAL` join,
/// and a positional `INSERT INTO t VALUES (…)`, atomic or not, are all bound
/// to the columns there when the module is created (DEC-1364.1).
fn reads_column(
    id: &ModuleId,
    definition: &str,
    table: &TableName,
    column: &str,
    dialect: &dyn Dialect,
) -> bool {
    dialect.may_name(definition, column) || names_table(id, definition, table, dialect)
}

/// Whether a module may name `table`: its definition holds the table's bare
/// name, or it is a trigger on it.
fn names_table(id: &ModuleId, definition: &str, table: &TableName, dialect: &dyn Dialect) -> bool {
    id.attached_to()
        .is_some_and(|on| on.schema == table.schema && on.name == table.name)
        || dialect.generation_names_table(definition, table)
}

/// Whether a change of a table may name the new column `column` of `table`.
/// A change of another table names it only as a foreign key's target, or as
/// a new partition's own entry on its parent's column.
#[allow(clippy::wildcard_enum_match_arm)]
fn names_column(
    change: &Change,
    table: &TableName,
    column: &str,
    partitions: &Partitions,
    dialect: &dyn Dialect,
) -> bool {
    let named = |text: &str| dialect.may_name(text, column);
    let listed = |columns: &[pbps_model::ColumnName]| columns.iter().any(|c| c.raw() == column);
    if let Change::Constraint(ConstraintChange::AddForeignKey { constraint, .. }) = change
        && &constraint.references_table == table
        && listed(&constraint.references_columns)
    {
        return true;
    }
    // A partition created under the table sets its own default or NOT NULL,
    // and builds its own indexes and checks, on the parent's columns right
    // after its `CREATE`, so it needs each column one of them names (#1692
    // review).
    if let Change::Table(TableChange::CreateTable { table: t, .. }) = change
        && let Some(of) = &t.partition_of
        && &of.parent == table
        && (of.columns.contains_key(column)
            || t.indexes.values().any(|index| {
                index
                    .columns
                    .iter()
                    .any(|c| c.key.column().is_some_and(|c| c.raw() == column))
                    || listed(&index.include)
                    || named(&index_text(index))
            })
            || t.checks.values().any(|check| named(&check.expression)))
    {
        return true;
    }
    // A standing partition's own default, NOT NULL, index or check on the
    // parent's column needs it too (#1692 review). A default says its parent;
    // the others are told by the declared partitions, so a change of a table
    // that is no partition of this one never waits for its column.
    let partition_own = match change {
        Change::Partition(PartitionChange::SetPartitionDefault { parent, .. }) => parent == table,
        Change::Partition(PartitionChange::SetPartitionNotNull { .. })
        | Change::Index(IndexChange::AddIndex { .. })
        | Change::Constraint(ConstraintChange::AddCheck { .. }) => change
            .table()
            .is_some_and(|t| partitions.holding(table).skip(1).any(|p| p == t)),
        _ => false,
    };
    if change.table() != Some(table) && !partition_own {
        return change.table().is_none();
    }
    match change {
        Change::Column(ColumnChange::AddColumn { column: c, .. }) => {
            column_expression(c).is_some_and(named)
        }
        Change::Column(ColumnChange::AlterColumnDefault { column: c, to, .. }) => {
            c.name == column.into() || to.as_deref().is_some_and(named)
        }
        Change::Partition(PartitionChange::SetPartitionDefault {
            column: c,
            to,
            fallback,
            ..
        }) => c.raw() == column || to.as_deref().or(fallback.as_deref()).is_some_and(named),
        Change::Partition(PartitionChange::SetPartitionNotNull { column: c, .. }) => {
            c.raw() == column
        }
        Change::Column(ColumnChange::AlterColumnExpression { column: c, to, .. }) => {
            c.name == column.into() || named(to)
        }
        Change::Column(ColumnChange::AlterColumnType { column: c, .. })
        | Change::Column(ColumnChange::AlterColumnNullability { column: c, .. })
        | Change::Column(ColumnChange::SetColumnDeprecated { column: c, .. }) => {
            c.name == column.into()
        }
        Change::Table(TableChange::EditStoredTypes { columns, .. }) => {
            columns.iter().any(|c| c.column == column.into())
        }
        Change::Constraint(ConstraintChange::AddCheck { constraint, .. }) => {
            named(&constraint.expression)
        }
        Change::Index(IndexChange::AddIndex { index, .. }) => {
            index
                .columns
                .iter()
                .any(|c| c.key.column().is_some_and(|c| c.raw() == column))
                || listed(&index.include)
                || named(&index_text(index))
        }
        Change::Constraint(ConstraintChange::AddUnique { constraint, .. }) => {
            listed(&constraint.columns)
        }
        Change::Constraint(ConstraintChange::SetPrimaryKey { to, .. }) => {
            to.as_ref().is_none_or(|pk| listed(&pk.columns))
        }
        Change::Constraint(ConstraintChange::AddForeignKey { constraint, .. }) => {
            listed(&constraint.columns)
        }
        _ => true,
    }
}

/// Whether a change acts on `table`, or on a table referencing it. A change
/// that names no table is held to anything.
#[allow(clippy::wildcard_enum_match_arm)]
fn touches(change: &Change, table: &TableName) -> bool {
    // A shared type has its own identity. Treating its table-less change as
    // touching every table reverses a type-to-table slot handover. A package
    // is the same: its install script names no table of the plan, and its
    // place is the class and edge of its own (DEC-2447.6).
    if matches!(
        change,
        Change::TypeValue(TypeValueChange::AddEnumValue { .. })
            | Change::TypeValue(TypeValueChange::AlterDomain { .. })
            | Change::TypeValue(TypeValueChange::RenameEnumValue { .. })
            | Change::TypeValue(TypeValueChange::EnumRebuild {
                step: pbps_model::EnumRebuildStep::Create { .. }
                    | pbps_model::EnumRebuildStep::Swap { .. },
                ..
            })
            | Change::Type(_)
            | Change::Extension(_)
    ) {
        return false;
    }
    if crate::order::generated::needs_complete(change, table) {
        return true;
    }
    match change {
        Change::Constraint(ConstraintChange::AddForeignKey {
            table: t,
            constraint,
            ..
        }) => t == table || &constraint.references_table == table,
        Change::Table(TableChange::CreateTable { .. }) => true,
        other => other.table().is_none_or(|t| t == table),
    }
}

/// Every dependent of a module this plan drops that the plan does not remove
/// before that drop, named: the apply's question, asked of the saved plan as
/// it stands. Empty when the plan accounts for everything — which is what
/// [`weave`] leaves it in.
/// The generated columns whose expression change releases them from a module
/// this plan drops, named as that change names them (DEC-1168.1). `weave`
/// puts the module's drop after each such change; this is how
/// [`after_the_rebuilds`] knows not to move it past that drop.
fn released(
    cs: &ChangeSet,
    found: &BTreeMap<ModuleId, Vec<Dependent>>,
    partitions: &Partitions,
    view: &(impl View + ?Sized),
) -> BTreeSet<ColumnRef> {
    let parts = projected_parts(view.names().changes());
    let mut out = BTreeSet::new();
    for (root, _) in dropped_modules(cs) {
        for d in found.get(&root).into_iter().flatten() {
            if !matches!(
                d.holds,
                Holds::TablePart {
                    part: Part::Generated(_),
                    ..
                }
            ) {
                continue;
            }
            if let Some(i) = find(view, &parts, &d.holds, partitions, REMOVES)
                && let Change::Column(ColumnChange::AlterColumnExpression { column, .. }) =
                    &cs.changes[i].change
            {
                out.insert(column.clone());
            }
        }
    }
    out
}

///
/// `partitions` is the relation of the schema the plan was made over: a
/// parent's column change releases its partitions' parts (DEC-1699.1).
pub fn unaccounted(
    cs: &ChangeSet,
    found: &BTreeMap<ModuleId, Vec<Dependent>>,
    partitions: &Partitions,
    view: &PhysicalSources<'_>,
) -> Vec<String> {
    let parts = projected_parts(view.names().changes());
    let mut out = Vec::new();
    for (root, _) in dropped_modules(cs) {
        let (Some(deps), Some(at)) = (found.get(&root), span(&cs.changes, &root)) else {
            continue;
        };
        for d in deps {
            let removed_first = find(view, &parts, &d.holds, partitions, REMOVES)
                .or_else(|| find(view, &parts, &d.holds, partitions, REMOVES_WITH_OWNER))
                .is_some_and(|i| i < at.drop_at)
                || taken_by_its_parent(&cs.changes, &d.holds, at.drop_at);
            if !removed_first {
                out.push(format!(
                    "{} depends on `{root}`",
                    pbps_model::escape::Escaped(&d.described),
                    root = root.shown()
                ));
            }
        }
    }
    out
}

type Step = usize;

/// The table and its column expressions.
const AT_CREATE: Step = 0;
/// The primary key's and unique constraints' indexes.
const KEYS: Step = 1;
/// The checks.
const CHECKS: Step = 2;

/// The step of a new table's `k`th index in name order: its expression is
/// set at the step, and the index arrives at the next.
fn index_step(k: usize) -> Step {
    CHECKS + 1 + 2 * k
}

/// What a change brings into the relation namespace ([`relations_brought`]).
pub enum Brought {
    /// A relation under a name the plan declares.
    Named(TableName),
    /// The index of this table's unnamed primary key, whose name the engine
    /// chooses (`key_arrivals`).
    Key(TableName),
}

/// The relations a change brings into the namespace: by the name they
/// arrive under, or, for an unnamed key's index, by its table, the engine
/// choosing the name ([`Brought`]). An index's name is a relation's on
/// PostgreSQL, as is a view's.
#[allow(clippy::wildcard_enum_match_arm)]
fn relations_brought(change: &Change) -> Vec<(Step, Brought)> {
    let index = |table: &TableName, name: &str| {
        Brought::Named(TableName {
            schema: table.schema.clone(),
            name: name.to_owned(),
        })
    };
    // A key's index: its name, or the one the engine generates (#1619).
    let key = |table: &TableName, pk: &pbps_model::PrimaryKey| match &pk.name {
        Some(n) => index(table, n.raw()),
        None => Brought::Key(table.clone()),
    };
    let one = match change {
        Change::Table(TableChange::CreateTable { name, table, .. }) => {
            let mut out = vec![(AT_CREATE, Brought::Named(name.clone()))];
            out.extend(
                table
                    .indexes
                    .keys()
                    .enumerate()
                    .map(|(k, n)| (index_step(k) + 1, index(name, n.raw()))),
            );
            out.extend(table.unique.keys().map(|n| (KEYS, index(name, n.raw()))));
            out.extend(table.primary_key.as_ref().map(|pk| (KEYS, key(name, pk))));
            return out;
        }
        Change::Table(TableChange::RenameTable { to, .. }) => vec![Brought::Named(to.clone())],
        Change::Index(IndexChange::AddIndex { table, name, .. })
        | Change::Constraint(ConstraintChange::AddUnique { table, name, .. }) => {
            vec![index(table, name.raw())]
        }
        Change::Constraint(ConstraintChange::SetPrimaryKey {
            table,
            to: Some(pk),
            ..
        }) => vec![key(table, pk)],
        Change::Module(ModuleChange::CreateModule {
            id: ModuleId::Named(name),
            module,
        }) if module.kind == ModuleKind::View => {
            vec![Brought::Named(name.clone())]
        }
        _ => Vec::new(),
    };
    // A one-statement change's relation exists only once its statement has
    // run, after the statement's own text is resolved: measured on 18, an
    // index filter or expression naming the index, and a view naming the
    // view, each fail (#1617 review). Only a new table is seen by its own
    // defaults and checks, which `AT_CREATE` above keeps.
    one.into_iter().map(|b| (AT_CREATE + 1, b)).collect()
}

/// The expressions a change creates, each with its [`Step`] and what holds
/// it.
#[allow(clippy::wildcard_enum_match_arm)]
fn expressions_set(change: &Change) -> Vec<(Step, String, String)> {
    let column = |table: &TableName, name: &str, c: &pbps_model::Column| {
        column_expression(c).map(|e| {
            (
                format!("{}'s default or expression", table.column(name).shown()),
                e.to_owned(),
            )
        })
    };
    if let Change::Table(TableChange::CreateTable { name, table, .. }) = change {
        let at = |step: Step| move |(whose, text): (String, String)| (step, whose, text);
        let mut out: Vec<(Step, String, String)> = table
            .columns
            .iter()
            .filter_map(|(n, c)| column(name, n.raw(), c))
            .map(at(AT_CREATE))
            .collect();
        // A partition's own defaults, as a column's (#1578).
        out.extend(
            table
                .partition_of
                .iter()
                .flat_map(|of| of.columns.iter())
                .filter_map(|(n, own)| {
                    own.default
                        .clone()
                        .map(|d| (format!("{}'s own default", name.column(n).shown()), d))
                })
                .map(at(AT_CREATE)),
        );
        out.extend(
            table
                .checks
                .iter()
                .map(|(n, c)| {
                    (
                        format!("check {n} on {name}", name = name.shown(), n = n.shown()),
                        c.expression.clone(),
                    )
                })
                .map(at(CHECKS)),
        );
        // Counted over every index, so `k` matches `relations_brought`.
        out.extend(
            table
                .indexes
                .iter()
                .enumerate()
                .filter(|(_, (_, ix))| ix.holds_expression() || ix.filter.is_some())
                .map(|(k, (n, ix))| {
                    (
                        index_step(k),
                        format!("index {n} on {name}", name = name.shown(), n = n.shown()),
                        index_text(ix),
                    )
                }),
        );
        return out;
    }
    let one: Vec<(String, String)> = match change {
        Change::Column(ColumnChange::AddColumn {
            table,
            name,
            column: c,
            ..
        }) => column(table, name.raw(), c).into_iter().collect(),
        Change::Column(ColumnChange::AlterColumnDefault {
            column,
            to: Some(to),
            ..
        }) => vec![(
            format!("{column}'s default", column = column.shown()),
            to.clone(),
        )],
        Change::Partition(PartitionChange::SetPartitionDefault {
            table,
            column,
            to,
            fallback,
            ..
        }) => to
            .as_ref()
            .or(fallback.as_ref())
            .map(|text| {
                (
                    format!("{}'s default", table.column(column).shown()),
                    text.clone(),
                )
            })
            .into_iter()
            .collect(),
        Change::Column(ColumnChange::AlterColumnExpression { column, to, .. }) => {
            vec![(
                format!("{column}'s generation expression", column = column.shown()),
                to.clone(),
            )]
        }
        Change::Constraint(ConstraintChange::AddCheck {
            table,
            name,
            constraint,
        }) => vec![(
            format!(
                "check {name} on {table}",
                table = table.shown(),
                name = name.shown()
            ),
            constraint.expression.clone(),
        )],
        Change::Index(IndexChange::AddIndex {
            table, name, index, ..
        }) => vec![(
            format!(
                "index {name} on {table}",
                table = table.shown(),
                name = name.shown()
            ),
            index_text(index),
        )],
        Change::Module(ModuleChange::CreateModule { id, module })
        | Change::Module(ModuleChange::AlterModule { id, module, .. }) => {
            vec![(format!("{id}", id = id.shown()), module.definition.clone())]
        }
        _ => Vec::new(),
    };
    one.into_iter()
        .map(|(whose, text)| (AT_CREATE, whose, text))
        .collect()
}

/// The white space `regclass` input skips: the scanner's six, vertical tab
/// among them, which `char::is_ascii_whitespace` leaves out. Measured on 18:
/// `E'pg_class\013'` is `pg_class`, and a no-break space is part of the name
/// (#1589 review).
fn is_input_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0b' | '\x0c')
}

/// A literal that is wholly a relation's name, as `regclass` input reads one:
/// its optional schema and its name. `None` for anything else.
///
/// Measured on 18 (#1589 review), as the input's identifier splitter reads it:
/// - an unquoted part runs to a dot or ASCII white space, so `'app.a-b'`
///   names `"a-b"`;
/// - only ASCII letters fold, so `'app.ixÄ'` names `"ixÄ"` and not `"ixä"`;
/// - white space, [`is_input_space`], is allowed around the dot;
/// - an input of ASCII digits alone is an OID, not a name: `'1259'` is
///   `pg_class`;
/// - `'-'` exactly is OID 0, while `' -'` and `'"-"'` are names
///   (#1589 review);
/// - each part, quoted or not, is cut silently to the identifier limit, in
///   the database's encoding: 64 `a`s name the 63-`a` relation (#1593). See
///   [`truncated`] for a part whose cut that encoding decides.
fn relation_literal(contents: &str) -> Option<(Option<String>, String)> {
    // `-` alone, exactly, is the input's spelling of no relation (OID 0).
    if contents == "-" || (!contents.is_empty() && contents.bytes().all(|b| b.is_ascii_digit())) {
        return None;
    }
    let mut parts = Vec::new();
    let mut rest = contents.trim_matches(is_input_space);
    loop {
        let (part, after) = if let Some(quoted) = rest.strip_prefix('"') {
            let mut name = String::new();
            let mut chars = quoted.char_indices();
            let end = loop {
                match chars.next()? {
                    (at, '"') if quoted[at + 1..].starts_with('"') => {
                        name.push('"');
                        chars.next();
                    }
                    (at, '"') => break at + 1,
                    (_, ch) => name.push(ch),
                }
            };
            (name, &quoted[end..])
        } else {
            let end = rest
                .find(|c: char| c == '.' || is_input_space(c))
                .unwrap_or(rest.len());
            if end == 0 {
                return None;
            }
            (rest[..end].to_ascii_lowercase(), &rest[end..])
        };
        if part.is_empty() {
            return None;
        }
        parts.push(truncated(part));
        let after = after.trim_start_matches(is_input_space);
        if after.is_empty() {
            break;
        }
        rest = after.strip_prefix('.')?.trim_start_matches(is_input_space);
    }
    match parts.len() {
        1 => Some((None, parts.pop()?)),
        // A catalog's name before the schema is the current database's.
        2 | 3 => {
            let name = parts.pop()?;
            Some((parts.pop(), name))
        }
        _ => None,
    }
}

/// `part` cut to PostgreSQL's identifier limit, as the identifier splitter
/// cuts it, wherever that cut is the same in every server encoding: when the
/// part's first 63 bytes are ASCII, which is one byte in each of them.
///
/// The splitter counts bytes of the database's encoding, which this scan
/// does not know (an offline plan has no target). Measured on 18, 62 `a`s
/// then `é` is 64 bytes in UTF-8 and is cut to the 62 `a`s there, but is 63
/// bytes in a LATIN1 or WIN1252 database and names a relation of that whole
/// name. So a
/// part with other characters inside the limit is kept whole. A cut by
/// UTF-8 would read that literal as a later 62-`a` index and refuse a
/// valid plan (#1627 review). Kept whole, it is longer than any declared
/// name and matches no arrival: at worst a missed reference, the failed
/// apply DEC-1576.1 accepts.
fn truncated(mut part: String) -> String {
    let limit = 63; // PostgreSQL identifier bytes, unchanged from the engine adapter.
    if part.len() > limit && part.as_bytes()[..limit].is_ascii() {
        part.truncate(limit);
    }
    part
}

#[cfg(test)]
#[path = "deployment_tests.rs"]
mod tests;

#[cfg(test)]
mod policy_message_tests {
    use super::*;
    use pbps_model::ConstraintChange;

    #[test]
    fn policy_rebuild_refusals_show_descriptions_once_and_keep_raw_keys() {
        for (raw, shown) in [
            (
                "policy\n\u{1b}[31m\u{202e}名前",
                r"policy\n\u{1b}[31m\u{202e}名前",
            ),
            (
                r"policy\n\u{1b}[31m\u{202e}名前",
                r"policy\\n\\u{1b}[31m\\u{202e}名前",
            ),
            ("名前_ünï", "名前_ünï"),
        ] {
            let table = TableName::new("app", "t");
            let dependent = Dependent {
                described: raw.into(),
                holds: Holds::TablePart {
                    table: table.clone(),
                    part: Part::Policy(raw.into()),
                },
            };
            assert_eq!(
                removal_of(&dependent, &Schema::default(), &IdsFile::default(), None).unwrap_err(),
                format!(
                    "{shown}: explicitly remove or replace the dependent policy in the declarations"
                )
            );
            assert_eq!(dependent.described, raw);
            assert!(
                matches!(&dependent.holds, Holds::TablePart { part: Part::Policy(name), .. } if name == raw)
            );
            let check = Dependent {
                described: raw.into(),
                holds: Holds::TablePart {
                    table: table.clone(),
                    part: Part::Check(raw.into()),
                },
            };
            assert_eq!(
                removal_of(&check, &Schema::default(), &IdsFile::default(), None).unwrap(),
                Change::Constraint(ConstraintChange::DropCheck {
                    table,
                    name: raw.into()
                })
            );
        }
    }
}

#[cfg(test)]
mod package_tests {
    use super::*;
    use pbps_model::ExtensionChange;
    use pbps_model::RoleChange;

    /// A table-less change is held to every table, which would put a package's
    /// create behind or among table changes it has nothing to do with (as a
    /// type's would reverse a slot handover). A package touches none.
    #[test]
    fn a_package_touches_no_table_though_another_table_less_change_touches_every_one() {
        let table = TableName::new("app", "t");
        let create = Change::Extension(ExtensionChange::CreateExtension {
            uid: "e_aaaaaa".parse().unwrap(),
            name: "citext".into(),
            definition: pbps_model::Extension {
                schema: "ext".into(),
                version: "1.6".into(),
            },
            requires: Default::default(),
        });
        assert!(!touches(&create, &table));
        let role = Change::Role(RoleChange::CreateRole {
            uid: "r_aaaaaa".parse().unwrap(),
            name: "reader".into(),
        });
        assert!(touches(&role, &table));
    }
}
