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
//! an engine; the reads are each engine's `module_dependents`.

#[cfg(test)]
use pbps_diff::order::PlanningPlan;
pub(crate) mod schedule;
#[cfg(not(test))]
pub(crate) use pbps_diff::order::deployment::{
    Sources, dropped_modules, standing_partitions, unaccounted, untouched_module_dependents,
};

use pbps_model::ValueSource;
#[cfg(test)]
use pbps_model::part_effects::{DefaultChange, Effect, Origin, Part as DependencyPart, PartEffect};
#[cfg(test)]
use pbps_model::physical_sources::{ColumnAt, Located, Owner, PhysicalSources};
#[cfg(test)]
use pbps_model::plan_names::{At, PlanNames};

/// Each rebuild of the projection borrows the current immutable order. A
/// splice must release that view; the next lookup then sees the new boundary.
#[derive(Clone, Copy)]
#[cfg(test)]
pub(crate) struct Sources<'a> {
    pub before: pbps_diff::Side<'a>,
    pub after: &'a IdsFile,
}

#[cfg(test)]
impl Sources<'_> {
    pub(crate) fn project<'p>(
        &'p self,
        changes: &'p [PlannedChange],
    ) -> Result<PhysicalSources<'p>, String> {
        let names = PlanNames::of(changes, self.after).map_err(|e| e.to_string())?;
        PhysicalSources::of(names, self.before.schema, self.before.ids).map_err(|e| e.to_string())
    }
}

// The regression counts actual classifier calls through the dependent walk.
// A cache constructed but then ignored must not appear to save work.
#[inline]
#[cfg(test)]
fn part_effects(change: &Change) -> Vec<PartEffect<'_>> {
    #[cfg(test)]
    part_effect_tests::record_projection();
    change.part_effects()
}

// A cache borrows the same immutable slice as the physical-source view.
// Every splice releases both; the next view projects the new steps (DEC-1981.1).
#[cfg(test)]
fn projected_parts(changes: &[PlannedChange]) -> Vec<Vec<PartEffect<'_>>> {
    changes.iter().map(|p| part_effects(&p.change)).collect()
}

#[cfg(test)]
fn boundary(changes: &[PlannedChange], i: usize) -> At {
    if i == changes.len() {
        At::End
    } else {
        At::Before(i)
    }
}

use std::collections::BTreeMap;
#[cfg(test)]
use std::collections::BTreeSet;

use pbps_dialect::Dialect;
#[cfg(test)]
use pbps_diff::order::expand::{self, Added, Addition, Anchor, Expansion, Order, Rewrite, expand};
#[cfg(test)]
use pbps_diff::order::{Schedule, Source};
use pbps_model::ColumnChange;
use pbps_model::ConstraintChange;
use pbps_model::IndexChange;
use pbps_model::ModuleChange;
use pbps_model::PartitionChange;
#[cfg(test)]
use pbps_model::RowChange;
use pbps_model::TableChange;
#[cfg(test)]
use pbps_model::TablePropertyChange;
#[cfg(test)]
use pbps_model::resolver::OrderReason;
use pbps_model::{Change, ChangeSet, ModuleId, ModuleKind, Partitions, Schema, TableName};
#[cfg(test)]
use pbps_model::{ColumnRef, IdsFile, ModuleDeps, PlannedChange};
#[cfg(test)]
use pbps_pg::modules::{Dependent, Holds, Part};

/// A name in a schema that an unnamed primary key's index cannot take
/// (#1645): a relation's of any kind, a composite type's included, or a
/// constraint's in that schema, on any of its tables. Measured on 16 and 18:
/// either makes the engine number the key's index (`_pkey1`), and a
/// constraint of that name in another schema, an enum or a domain does not.
///
/// The engine that reads them converts its own rows into this record; the
/// replay below judges only these fields.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct KeyNameHolder {
    pub name: TableName,
    /// The table an index or a constraint belongs to, or whose column owns a
    /// sequence, which moves and goes with it (measured on 16 and 18, #1729
    /// review); `None` for any other relation, a table among them.
    pub owner: Option<TableName>,
    /// Whether it is a primary key's index or constraint.
    pub primary_key: bool,
    /// Whether it is a constraint rather than a relation: a check and an
    /// index of one name on one table are two holders, and dropping one
    /// leaves the other.
    pub constraint: bool,
    /// The trigger whose `pg_constraint` row it is (`contype = 't'`), by the
    /// trigger's own name, which `DROP TRIGGER` frees it with (measured on 16
    /// and 18, #1738). The row is named after the trigger when it is created,
    /// but `ALTER TRIGGER ... RENAME` renames only the trigger, and an
    /// ordinary trigger may then take the row's name (measured, #1752
    /// review). An ordinary trigger has no row and holds no name.
    pub trigger: Option<String>,
    /// A clone's parent trigger, from `tgparentid`. Its drop frees this row
    /// even when the partition is in another schema (DEC-2101.1).
    pub parent_trigger: Option<ModuleId>,
    /// Whether this constraint trigger is a row trigger on a partitioned
    /// table, producing companions when partitions arrive (DEC-2101.1).
    pub clones_to_partitions: bool,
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
#[cfg(test)]
pub(crate) fn dropped_modules(changes: &ChangeSet) -> Vec<(ModuleId, ModuleKind)> {
    let mut out: Vec<(ModuleId, ModuleKind)> = Vec::new();
    for p in &changes.changes {
        let found = match &p.change {
            Change::Module(ModuleChange::AlterModule { id, module }) => {
                Some((id.clone(), module.kind))
            }
            Change::Module(ModuleChange::DropModule { id, kind }) => Some((id.clone(), *kind)),
            _ => None,
        };
        if let Some(found) = found
            && !out.iter().any(|(id, _)| *id == found.0)
        {
            out.push(found);
        }
    }
    out
}

/// The declared modules among the dependents that this plan does not touch:
/// the ones the plan has to rebuild around the module under them, and has to
/// ask the differ to, so their grants and `PUBLIC` execute are restated with
/// them (`pbps_diff::diff_rebuilding`).
#[allow(clippy::wildcard_enum_match_arm)]
#[cfg(test)]
pub(crate) fn untouched_module_dependents(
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
#[cfg(test)]
struct Span {
    drop_at: usize,
    create_at: Option<usize>,
}

#[allow(clippy::wildcard_enum_match_arm)]
#[cfg(test)]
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

// These callers ask different questions of the same part address. Parent
// reach belongs to removal above, never to exact restoration (DEC-1699.1).
#[allow(clippy::wildcard_enum_match_arm)]
#[cfg(test)]
fn exact_dependent(part: &DependencyPart<'_>, holds: &Holds) -> bool {
    match (part, holds) {
        (DependencyPart::Module { id, .. }, Holds::Module(module)) => *id == module,
        (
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
#[cfg(test)]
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
#[cfg(test)]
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
#[cfg(test)]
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
#[cfg(test)]
pub(crate) fn standing_partitions(schema: &Schema, cs: &ChangeSet) -> Partitions {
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
#[cfg(test)]
fn reaches(changed: &TableName, table: &TableName, partitions: &Partitions) -> bool {
    changed == table || partitions.parent(table) == Some(changed)
}

/// Whether `change` edits this dependent in one step that drops and creates
/// it: a view's `AlterModule`, or a default changed from one expression to
/// another.
#[allow(clippy::wildcard_enum_match_arm)]
#[cfg(test)]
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
#[cfg(test)]
fn in_place_parts(change: &Change) -> Option<(Change, Change)> {
    Some(match change.clone() {
        Change::Module(ModuleChange::AlterModule { id, module }) => (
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

#[cfg(test)]
fn planned(
    change: Change,
    dialect: &dyn crate::certified_fixture::FixtureEmission,
) -> PlannedChange {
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
#[cfg(test)]
fn named_at(sources: &PhysicalSources<'_>, at: At, holds: &Holds) -> Option<Holds> {
    let Holds::TablePart { table, part } = holds else {
        return Some(holds.clone());
    };
    let (table, part) = match part {
        Part::Default(column) | Part::Generated(column) => {
            let Located::Present(here) = sources.locate(&table.column(column), at) else {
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
            let Located::Present(table) = sources.locate_table(table, at) else {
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
#[cfg(test)]
fn respell(
    p: &mut PlannedChange,
    holds: &Holds,
    dialect: &dyn crate::certified_fixture::FixtureEmission,
) {
    let Holds::TablePart { table, .. } = holds else {
        return;
    };
    match &mut p.change {
        Change::Constraint(ConstraintChange::DropCheck { table: t, .. })
        | Change::Constraint(ConstraintChange::AddCheck { table: t, .. })
        | Change::Index(IndexChange::DropIndex { table: t, .. })
        | Change::Index(IndexChange::AddIndex { table: t, .. }) => *t = table.clone(),
        _ => return,
    }
    p.risks = dialect.change_risks(&p.change);
}

#[allow(clippy::wildcard_enum_match_arm)]
#[cfg(test)]
fn respell_at(
    p: &mut PlannedChange,
    original: &Holds,
    sources: &PhysicalSources<'_>,
    at: At,
    dialect: &dyn crate::certified_fixture::FixtureEmission,
) -> Result<(), String> {
    let here = named_at(sources, at, original).ok_or_else(|| {
        "the dependent's physical source is unavailable at its insertion boundary".to_owned()
    })?;
    let Holds::TablePart {
        table,
        part: Part::Default(column),
    } = original
    else {
        respell(p, &here, dialect);
        return Ok(());
    };
    let Located::Present(located) = sources.locate(&table.column(column), at) else {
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
#[cfg(test)]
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

/// The first change matching `test` against the dependent's name at that
/// change's own position.
#[cfg(test)]
fn find(
    sources: &PhysicalSources<'_>,
    parts: &[Vec<PartEffect<'_>>],
    holds: &Holds,
    partitions: &Partitions,
    test: fn(&[PartEffect<'_>], &Holds, &Partitions) -> bool,
) -> Option<usize> {
    sources
        .names()
        .changes()
        .iter()
        .enumerate()
        .find_map(|(i, _)| {
            let partitions = partitions.at(sources.names(), At::End, At::Before(i));
            named_at(sources, At::Before(i), holds)
                .filter(|here| test(&parts[i], here, &partitions))
                .map(|_| i)
        })
}

/// A retired source is never the declarations' next holder of the same name.
#[cfg(test)]
fn as_declared(sources: &PhysicalSources<'_>, d: &Dependent) -> Option<Dependent> {
    Some(Dependent {
        described: d.described.clone(),
        holds: named_at(sources, At::End, &d.holds)?,
    })
}

/// The partition `table` is, as declared.
#[cfg(test)]
fn partition_of<'a>(
    declared: &'a Schema,
    table: &TableName,
) -> Option<&'a pbps_model::PartitionOf> {
    declared.tables.get(table)?.partition_of.as_ref()
}

/// The declared default of the column a partition's `column` is, on its
/// parent: what the engine copies into the partition and what it takes back
/// without one of its own.
#[cfg(test)]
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

/// The change that removes a dependent the plan does not remove yet.
#[cfg(test)]
fn removal_of(
    d: &Dependent,
    declared: &Schema,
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
        Holds::TablePart { table, part } => Ok(match part {
            Part::PrimaryKey(_) | Part::Unique(_) | Part::ForeignKey(_) | Part::Exclusion(_) => {
                unreachable!("outside the frozen module oracle")
            }
            Part::Check(name) => Change::Constraint(ConstraintChange::DropCheck {
                table: table.clone(),
                name: name.clone(),
            }),
            Part::Index(name) => Change::Index(IndexChange::DropIndex {
                table: table.clone(),
                name: name.clone(),
            }),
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
        // This test copy predates domain checks; the production weave puts
        // them back (`pbps_diff::order::deployment`, #2563 slice 3).
        Holds::DomainCheck { .. } => Err(format!(
            "{}: a domain check is woven by the production weave only",
            pbps_model::escape::Escaped(&d.described)
        )),
        Holds::Unrepresentable(why) => Err(format!(
            "{} — {why}",
            pbps_model::escape::Escaped(&d.described)
        )),
    }
}

/// The change that puts a declared dependent back.
#[cfg(test)]
fn restoration_of(
    d: &Dependent,
    declared: &Schema,
    located: Option<ColumnAt>,
) -> Result<Change, String> {
    let unsupported = || {
        format!(
            "{}: the declarations hold it, but not in a form pbps can restore",
            pbps_model::escape::Escaped(&d.described)
        )
    };
    match &d.holds {
        // See the removal copy above.
        Holds::DomainCheck { .. } => Err(unsupported()),
        Holds::Module(x) => {
            let module = declared.modules.get(x).ok_or_else(unsupported)?;
            Ok(Change::Module(ModuleChange::CreateModule {
                id: x.clone(),
                module: Box::new(module.clone()),
            }))
        }
        Holds::TablePart { table, part } => {
            let t = declared.tables.get(table).ok_or_else(unsupported)?;
            Ok(match part {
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
                Part::PrimaryKey(_)
                | Part::Unique(_)
                | Part::ForeignKey(_)
                | Part::Exclusion(_)
                | Part::Policy(_)
                | Part::Generated(_) => return Err(unsupported()),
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
#[cfg(test)]
fn default_location(sources: &PhysicalSources<'_>, original: &Holds, at: At) -> Option<ColumnAt> {
    let Holds::TablePart {
        table,
        part: Part::Default(column),
    } = original
    else {
        return None;
    };
    match sources.locate(&table.column(column), at) {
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
#[cfg(test)]
fn its_parents_once_attached(changes: &[PlannedChange], holds: &Holds) -> bool {
    attached_at(changes, holds).is_some()
}

/// Whether a check of a table this plan attaches goes with its parent's
/// before `drop_at`: attached first, and the parent's check of its name
/// dropped after the attach and before `drop_at`.
#[cfg(test)]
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
#[cfg(test)]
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
#[cfg(test)]
fn oracle_weave(
    cs: &mut PlanningPlan,
    found: &BTreeMap<ModuleId, Vec<Dependent>>,
    declared: &Schema,
    sources: Sources<'_>,
    dialect: &dyn crate::certified_fixture::FixtureEmission,
) -> Result<usize, String> {
    let roots = dropped_modules(cs);
    let mut refused: Vec<String> = Vec::new();
    let partitions = standing_partitions(declared, cs);
    let view = sources.project(&cs.changes)?;
    let parts = projected_parts(&cs.changes);
    for (root, _) in &roots {
        let Some(deps) = found.get(root) else {
            continue;
        };
        let blocked: Vec<Dependent> = deps
            .iter()
            .filter(|d| {
                let accounted = find(&view, &parts, &d.holds, &partitions, removes).is_some()
                    || find(&view, &parts, &d.holds, &partitions, removes_with_its_owner).is_some();
                matches!(d.holds, Holds::Unrepresentable(_))
                    || (!as_declared(&view, d).is_some_and(|d| d.managed(declared))
                        && !accounted
                        && !its_parents_once_attached(&cs.changes, &d.holds))
            })
            .cloned()
            .collect();
        if let Some(why) = pbps_pg::modules::unmanaged_refusal(root, &blocked, &Schema::default()) {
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
    if !refused.is_empty() {
        return Err(refused.join("\n\n"));
    }

    let before = cs.changes.len();
    let weave = Weave {
        roots: roots.iter().map(|(root, _)| root.clone()).collect(),
        found,
        declared,
        sources,
        dialect,
        partitions,
    };
    let given = pbps_diff::order::take(cs);
    #[cfg(test)]
    let old = expansion_oracle::expand(given.changes().clone(), &weave, expand::FACTOR);
    let done = expand(given, &weave, expand::FACTOR);
    #[cfg(test)]
    split_oracle::same_expansion(&done, &old, dialect);
    *cs = done?.changes;
    let added = cs.changes.len() - before;
    // A rebuild woven in here carries the index's declared parameters in its
    // `CREATE`, as the differ's own do (#1483 review). The parameter change
    // it subsumes is removed after the driver, which cannot remove a logical
    // change (DEC-1958.4).
    pbps_diff::order::normalize(cs);
    Ok(added)
}

/// Re-state the catalog ordering after other connected edges have been read;
/// a policy's owner can itself be another policy's referenced table.
#[cfg(test)]
fn module_order(
    cs: &ChangeSet,
    found: &BTreeMap<ModuleId, Vec<Dependent>>,
    declared: &Schema,
    sources: Sources<'_>,
    dialect: &dyn crate::certified_fixture::FixtureEmission,
) -> Result<Vec<Order>, String> {
    Weave {
        roots: dropped_modules(cs)
            .into_iter()
            .map(|(root, _)| root)
            .collect(),
        found,
        declared,
        sources,
        dialect,
        partitions: standing_partitions(declared, cs),
    }
    .order(&cs.changes)
}

/// [`weave`] as an expansion (#1958): for each dependent of each module the
/// plan drops, the steps that put it on the right side of the drop, one
/// obligation at a time in `found`'s order.
#[cfg(test)]
struct Weave<'a> {
    /// The modules the plan dropped before any rewrite: a split leaves a
    /// dependent view's drop behind, which is not a root of its own.
    roots: Vec<ModuleId>,
    found: &'a BTreeMap<ModuleId, Vec<Dependent>>,
    declared: &'a Schema,
    sources: Sources<'a>,
    dialect: &'a dyn crate::certified_fixture::FixtureEmission,
    partitions: Partitions,
}

/// What a dependent of a dropped module still needs.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg(test)]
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
#[cfg(test)]
struct Named {
    need: Need,
    described: String,
}

#[cfg(test)]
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

#[cfg(test)]
impl Weave<'_> {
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
        let view = self.sources.project(changes)?;
        let parts = projected_parts(changes);
        let partitions = &self.partitions;
        if find(&view, &parts, &d.holds, partitions, edits_in_place)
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
        if find(&view, &parts, &d.holds, partitions, removes_with_its_owner)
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
        ) && (find(&view, &parts, &d.holds, partitions, removes_with_its_owner).is_some()
            || find(&view, &parts, &d.holds, partitions, removes).is_some())
        {
            return Ok(None);
        }
        let removed_at = match find(&view, &parts, &d.holds, partitions, removes) {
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
        if find(&view, &parts, &d.holds, partitions, removes_with_its_owner).is_some() {
            return Ok(None);
        }
        let Some(kept) = as_declared(&view, d) else {
            return Ok(None);
        };
        if !kept.managed(self.declared) {
            return Ok(None);
        }
        let after = at.create_at.unwrap_or(removed_at);
        match find(&view, &parts, &d.holds, partitions, restores) {
            Some(j) if j > after => Ok(None),
            Some(_) | None => Ok(Some(Need::Restored {
                root: root.clone(),
                k,
            })),
        }
    }
}

#[cfg(test)]
impl Expansion for Weave<'_> {
    type Obligation = Named;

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
        let view = self.sources.project(changes)?;
        let parts = projected_parts(changes);
        match &named.need {
            Need::Split { root, k } => {
                let d = self.dependent(root, *k)?;
                let at = find(&view, &parts, &d.holds, partitions, edits_in_place)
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
                    "{} depends on `{root}`, which this plan drops",
                    pbps_model::escape::Escaped(&d.described),
                    root = root.shown()
                );
                match find(&view, &parts, &d.holds, partitions, removes) {
                    // Moved to the module's drop, ahead of everything from
                    // the drop to where the plan had it, and written with the
                    // names in force there (DEC-1958.2).
                    Some(i) => {
                        let mut moved = changes[i].clone();
                        respell_at(&mut moved, &d.holds, &view, At::Before(at.drop_at), dialect)?;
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
                            holds: named_at(&view, At::Before(at.drop_at), &d.holds).ok_or_else(
                                || {
                                    format!(
                                        "{}: physical source is unavailable",
                                        pbps_model::escape::Escaped(&d.described)
                                    )
                                },
                            )?,
                        };
                        let final_name = as_declared(&view, d).unwrap_or_else(|| here.clone());
                        let change = removal_of(
                            &final_name,
                            self.declared,
                            default_location(&view, &d.holds, At::Before(at.drop_at)),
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
                let removed_at = find(&view, &parts, &d.holds, partitions, removes)
                    .ok_or_else(|| format!("{named}: it is not removed"))?;
                let after = at.create_at.unwrap_or(removed_at);
                let kept = as_declared(&view, d)
                    .ok_or_else(|| format!("{named}: the declarations do not keep it"))?;
                match find(&view, &parts, &d.holds, partitions, restores) {
                    // Moved to right after the module's create, behind
                    // everything from where the plan had it to the create.
                    Some(j) => {
                        let mut moved = changes[j].clone();
                        respell_at(
                            &mut moved,
                            &d.holds,
                            &view,
                            boundary(changes, after + 1),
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
                        let here = named_at(&view, here_at, &d.holds).ok_or_else(|| {
                            format!(
                                "{}: physical source is unavailable",
                                pbps_model::escape::Escaped(&d.described)
                            )
                        })?;
                        let change = restoration_of(
                            &kept,
                            self.declared,
                            default_location(&view, &d.holds, here_at),
                        )?;
                        let mut added = planned(change, dialect);
                        respell(&mut added, &here, dialect);
                        Ok(Rewrite::Add {
                            added: vec![Added::Restoration(Addition {
                                of: after,
                                change: added,
                                anchor: Anchor::After(after),
                                reason: format!(
                                    "{} depends on `{root}`, which this plan rebuilds",
                                    pbps_model::escape::Escaped(&d.described),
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
        let view = self.sources.project(changes)?;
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
                    } => find(&view, &parts, &d.holds, partitions, removes).or_else(|| {
                        find(&view, &parts, &d.holds, partitions, removes_with_its_owner)
                    }),
                    Holds::Module(_) => find(&view, &parts, &d.holds, partitions, removes),
                    Holds::TablePart {
                        part: Part::Policy(_),
                        ..
                    } => find(&view, &parts, &d.holds, partitions, removes).or_else(|| {
                        find(&view, &parts, &d.holds, partitions, removes_with_its_owner)
                    }),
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
                    find(&view, &parts, &d.holds, partitions, removes).filter(|i| *i < at.drop_at)
                {
                    edges.push(catalog(
                        expand::Step::Plan(i),
                        expand::Step::Plan(at.drop_at),
                    ));
                }
                if let Some(create) = at.create_at
                    && let Some(j) =
                        find(&view, &parts, &d.holds, partitions, restores).filter(|j| *j > create)
                {
                    edges.push(restoring(expand::Step::Plan(create), expand::Step::Plan(j)));
                }
            }
        }
        Ok(edges)
    }
}

/// What the catalog says depends on what, with the order it sets.
#[cfg(test)]
fn catalog(before: expand::Step, after: expand::Step) -> Order {
    Order {
        before,
        after,
        source: Source::Catalog,
        reason: OrderReason::Structural,
    }
}

/// A restoration after what it is restored around.
#[cfg(test)]
fn restoring(before: expand::Step, after: expand::Step) -> Order {
    Order {
        before,
        after,
        source: Source::Catalog,
        reason: OrderReason::Restoration,
    }
}

#[cfg(test)]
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
#[cfg(test)]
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
#[cfg(test)]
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
            Change::Module(ModuleChange::AlterModule { id: x, module })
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
#[cfg(test)]
fn function_creates(cs: &ChangeSet) -> Vec<(String, usize)> {
    cs.changes
        .iter()
        .enumerate()
        .filter_map(|(i, p)| match &p.change {
            Change::Module(ModuleChange::AlterModule { id, module })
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
#[cfg(test)]
fn calls_one_of(text: &str, functions: &[(String, usize)]) -> bool {
    functions
        .iter()
        .any(|(name, _)| pbps_pg::generated::may_call(text, name))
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
#[cfg(test)]
fn oracle_split_new_tables(
    cs: &mut PlanningPlan,
    ids: &[&IdsFile],
    deps: &ModuleDeps,
    dialect: &dyn crate::certified_fixture::FixtureEmission,
) -> Result<usize, String> {
    #[cfg(test)]
    let mut old = cs.changes().clone();
    #[cfg(test)]
    let expected = split_oracle::split_new_tables(&mut old, ids, deps, dialect);

    let result = expand_new_tables(cs, ids, deps, dialect);
    #[cfg(test)]
    {
        assert_eq!(result, expected);
        split_oracle::same_plan(cs, &old, dialect);
    }
    result
}

#[cfg(test)]
fn expand_new_tables(
    cs: &mut PlanningPlan,
    ids: &[&IdsFile],
    deps: &ModuleDeps,
    dialect: &dyn crate::certified_fixture::FixtureEmission,
) -> Result<usize, String> {
    let empty = IdsFile::default();
    let generated = pbps_diff::order::generated::expand(
        cs,
        ids.first().copied().unwrap_or(&empty),
        deps,
        dialect,
    )?;
    if last_function_create(cs).is_none() {
        return Ok(0);
    }
    let taken = defaults_taken_by_rows(cs);
    let functions = function_creates(cs);
    let rule = pbps_diff::order::new_tables::NewTables {
        ids,
        functions: &functions,
        taken: &taken,
        dialect,
    };
    let before = cs.changes.len();
    *cs = expand(pbps_diff::order::take(cs), &rule, expand::FACTOR)?.changes;
    Ok(generated + cs.changes.len() - before)
}

#[cfg(test)]
#[path = "dependents/split_oracle.rs"]
mod split_oracle;

#[cfg(test)]
use pbps_diff::order;
#[cfg(test)]
#[path = "../../pbps-diff/tests/support/expansion.rs"]
mod expansion_oracle;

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
/// (`may_adopt`, DEC-1671.1), and none to one it could not, which `settle` orders: the
/// partition's index sinks to right after the parent's. What rests on it
/// between them sinks with it, by the same edges [`rests_on`] reads: a
/// foreign key on a unique one, a literal naming it, a replica identity on
/// it. What the parent's index needs runs before it already. A partition's
/// index the parent's rests on is a cycle no order satisfies, refused by name,
/// as is one that would carry a change that could create a table, a column
/// or a module: what rests on that is not read.
#[cfg(test)]
fn oracle_before_its_partitions_indexes(
    cs: &mut PlanningPlan,
    declared: &Schema,
    dialect: &dyn crate::certified_fixture::FixtureEmission,
) -> Result<(), String> {
    let adoptable_by = |parent: &TableName, index: &pbps_model::Index, c: &Change| {
        let Change::Index(IndexChange::AddIndex {
            table, index: own, ..
        }) = c
        else {
            return false;
        };
        declared
            .tables
            .get(table)
            .and_then(|t| t.partition_of.as_ref())
            .is_some_and(|of| of.parent == *parent)
            && pbps_diff::schema_diff::may_adopt(index, own, dialect)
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
    for (k, p) in cs.changes.iter().enumerate() {
        let Change::Index(IndexChange::AddIndex {
            table: parent,
            index,
            ..
        }) = &p.change
        else {
            continue;
        };
        for (j, q) in cs.changes.iter().enumerate() {
            if adoptable_by(parent, index, &q.change) {
                schedule.edge(k, j, Source::Effect, OrderReason::Structural);
                adoptions.push((k, j));
                if j < k {
                    stretch = Some(stretch.map_or((j, k), |(lo, hi)| (lo.min(j), hi.max(k))));
                }
            }
        }
    }
    let Some((lo, hi)) = stretch else {
        return Ok(());
    };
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
        Err(pbps_diff::order::Refusal::Cycle { members, .. }) => {
            // `k` is a parent's `AddIndex`, as every adoption's first end is.
            let named = |i: usize| {
                if let Change::Index(IndexChange::AddIndex { table, name, .. }) =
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
#[cfg(test)]
fn oracle_after_the_rows_that_leave(
    cs: &mut PlanningPlan,
    declared: &Schema,
) -> Result<(), String> {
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
#[cfg(test)]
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
        Change::Table(TableChange::DropTable { name, .. }) => other(name),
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
#[cfg(test)]
fn rests_on(
    later: &Change,
    earlier: &Change,
    dialect: &dyn crate::certified_fixture::FixtureEmission,
) -> bool {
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

#[cfg(test)]
fn oracle_after_their_parents_defaults(
    cs: &mut PlanningPlan,
    declared: &Schema,
    ids: &[&IdsFile],
    dialect: &dyn crate::certified_fixture::FixtureEmission,
) -> Result<usize, String> {
    #[cfg(test)]
    let mut old = cs.changes().clone();
    #[cfg(test)]
    let expected =
        parent_defaults_oracle::after_their_parents_defaults(&mut old, declared, ids, dialect);
    let before = cs.changes.len();
    let rule = pbps_diff::order::parent_defaults::ParentDefaults {
        initial: &cs.changes,
        declared,
        ids,
        dialect,
    };
    let result =
        pbps_diff::order::expand::expand(cs.clone(), &rule, pbps_diff::order::expand::FACTOR).map(
            |expanded| {
                *cs = expanded.changes;
                cs.changes.len() - before
            },
        );
    #[cfg(test)]
    {
        assert_eq!(result, expected);
        if result.is_ok() {
            parent_defaults_oracle::same_plan(cs, &old, dialect);
        }
    }
    result
}

#[cfg(test)]
#[path = "dependents/parent_defaults_oracle.rs"]
mod parent_defaults_oracle;

/// Takes the plan's `PUBLIC` decisions out, so that the passes below reorder
/// modules and what may need them without them (#687).
///
/// Each decision sorts directly after its routine's `CREATE` (DEC-687.1), in
/// the very stretch [`after_their_functions`] and [`weave`] reorder. There it
/// is one more change those passes must not overtake, and it chained a
/// routine's create to another routine's revoke: a cycle where none exists.
/// A decision depends only on its routine existing, so it is set aside and
/// put back by [`settle_public_execution`] once the order is final.
#[cfg(test)]
fn take_public_execution(cs: &mut PlanningPlan) -> pbps_diff::order::PublicDecisions {
    pbps_diff::order::take_public_execution(cs)
}

/// Puts each `PUBLIC` decision back directly after the last `CREATE` or
/// `ALTER` of its routine, which is where DEC-687.1 orders it. A decision
/// on a routine this plan does not create or rebuild goes ahead of the roles
/// and grants, where its class leaves it.
#[cfg(test)]
fn settle_public_execution(cs: &mut PlanningPlan, decisions: pbps_diff::order::PublicDecisions) {
    pbps_diff::order::settle_public_execution(cs, decisions)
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
#[cfg(test)]
fn oracle_after_the_rebuilds(
    cs: &mut PlanningPlan,
    released: &BTreeSet<ColumnRef>,
    deps: &ModuleDeps,
    declared: &pbps_model::Schema,
    mut schedule: Schedule,
    dialect: &dyn crate::certified_fixture::FixtureEmission,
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
                    )
                {
                    schedule.edge(earlier, later, Source::Effect, OrderReason::Structural);
                }
            }
        }
    }
    let last = last_function_create(cs);
    if last.is_none() && !has_handovers {
        return Ok(0);
    }
    let last = last.unwrap_or(0);
    let taken = defaults_taken_by_rows(cs);
    let functions = function_creates(cs);
    let calls = |text: &str| calls_one_of(text, &functions);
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
        if pbps_diff::order::generated::is_part(p) {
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
        schedule.edge(last, i, Source::Lexical, OrderReason::Structural);
    }
    let count = moves.iter().filter(|m| **m).count();
    let settled = schedule.settle(cs.clone()).map_err(|refusal| {
        if has_handovers {
            refusal.describe(cs)
        } else {
            refusal.to_string()
        }
    })?;
    let count = if has_handovers {
        pbps_diff::order::schedule::moved(&settled.sequence)
    } else {
        count
    };
    *cs = settled.changes;
    let held = after_their_functions(cs, deps, &Partitions::of(declared))?;
    pbps_diff::order::generated::settle(cs, declared, deps, dialect)?;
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
#[cfg(test)]
fn split_moving_defaults(
    cs: &mut PlanningPlan,
    declared: &Schema,
    dialect: &dyn crate::certified_fixture::FixtureEmission,
) {
    let functions = function_creates(cs);
    pbps_diff::order::split_moving_defaults(cs, declared, dialect, &functions);
}

/// The literals in the plan's expressions that may name a relation this plan
/// brings into being only after them (#1576, DEC-1576.1). PostgreSQL resolves
/// `'app.ix'::regclass` when the expression is created, so a default, check,
/// index or generation expression set before that relation's create fails
/// the apply. The apply rolls back, but the plan was approved.
///
/// The planner does not reorder for it: the differ puts expressions ahead of
/// the indexes and views that are the usual such relations, and a move would
/// pass rows the plan writes and the checks that judge them. The approver
/// splits the change instead, which the message says how to do.
///
/// A literal is a candidate only when the whole of it reads as the
/// relation's name, as an OID-alias input reads one ([`relation_literal`]),
/// in the arrival's schema or, unqualified, in the expression's. A literal
/// that merely contains the name is none. Each candidate is then looked up
/// on the target ([`LaterName`]), so one that already resolves is not
/// refused. One that is the name and is not cast can still be refused; the
/// remedy then costs a second plan, where missing a reference costs a failed
/// apply.
///
/// "Later" is by statement, not only by change: a new table's own indexes
/// are created after its defaults and checks ([`Step`], #1592).
///
/// `holders` are what holds an unnamed key's candidate names on the target
/// now ([`key_name_prefixes`]), read by a connected plan. With them, each
/// key's index arrives under the name the engine will choose
/// ([`key_arrivals`], #1645). Without them, offline, it arrives under
/// `<table>_pkey`, and that schema is asked whether a relation holds the name
/// now, which only the target can say.
pub(crate) fn names_a_later_relation(
    cs: &ChangeSet,
    dialect: &dyn Dialect,
    holders: Option<&[KeyNameHolder]>,
    baseline: &Schema,
) -> Vec<LaterName> {
    let mut arrivals: Vec<Arrival> = Vec::new();
    let mut keys: Vec<Arrival> = Vec::new();
    for (i, p) in cs.changes.iter().enumerate() {
        for (step, brought) in relations_brought(&p.change) {
            match brought {
                Brought::Named(r) => arrivals.push(((i, step), r)),
                Brought::Key(table) => keys.push(((i, step), table)),
            }
        }
    }
    let (keyed, told) = key_arrivals(cs, dialect, keys, &arrivals, holders, baseline);
    arrivals.extend(keyed.iter().cloned());
    // The names the target may hold now, which offline is every key's: one
    // held makes the engine number the index instead, and the literal names
    // what holds it (#1619).
    let generated: Vec<TableName> = if told {
        Vec::new()
    } else {
        keyed.into_iter().map(|(_, r)| r).collect()
    };
    let mut found = Vec::new();
    for (i, p) in cs.changes.iter().enumerate() {
        let Some(scope) = expression_schema(&p.change) else {
            continue;
        };
        // Where an unqualified name is looked up, in order: `pg_catalog`
        // ahead of the write path, the expression's own schema (`None` is a
        // path the scan cannot read).
        let searched = |path: Vec<String>| {
            let mut path: Vec<String> = path.into_iter().filter(|s| s != "pg_temp").collect();
            if !path.iter().any(|s| s == "pg_catalog") {
                path.insert(0, "pg_catalog".to_owned());
            }
            Some(path)
        };
        let written = searched(vec![scope.to_owned()]);
        // A routine's string body is analysed under its own `SET
        // search_path`, which the engine applies before the validator runs;
        // an atomic body and a view are parsed under the session's, the write
        // path. Measured on 16 and 18 (#1599 review).
        // Only a routine's body is a string the engine analyses: a view's
        // or a trigger's literals are data, read once (#1599 review).
        let header = if let Change::Module(ModuleChange::CreateModule { module, .. })
        | Change::Module(ModuleChange::AlterModule { module, .. }) = &p.change
            && matches!(module.kind, ModuleKind::Function | ModuleKind::Procedure)
        {
            Some(routine_header(&module.definition, dialect))
        } else {
            None
        };
        let own = header.as_ref().map(|h| match &h.path {
            Some(Some(path)) => searched(path.clone()),
            Some(None) => written.clone(),
            None => None,
        });
        for (step, whose, text) in expressions_set(&p.change) {
            let here = (i, step);
            let outer = dialect.lexicon().string_literals(&text);
            // A routine's string body is itself a literal, and its own
            // literals are bound as it is created: under the
            // `check_function_bodies = on` the framing pins, a SQL body is
            // analysed then, as an atomic body and a view are. So they are
            // read one level in. A PL/pgSQL body binds them only when it
            // runs, and is read alike: a refusal there costs a second plan, a
            // missed one a failed apply (#1599 review).
            // A header the scan could not read to its end may hold its body
            // in any literal, so every one is read one level in.
            let inner: Vec<String> = match &header {
                Some(RoutineHeader {
                    body: Some(body), ..
                }) => dialect.lexicon().string_literals(body),
                Some(RoutineHeader { unsure: true, .. }) => outer
                    .iter()
                    .flat_map(|l| dialect.lexicon().string_literals(l))
                    .collect(),
                _ => Vec::new(),
            };
            // A string body's literals are only checked as it is created, so
            // they bind nothing: any schema on the path that holds the name
            // then satisfies them. Every other literal is bound where it is
            // first found (#1599 review).
            let literals = outer.into_iter().map(|l| (l, &written, false)).chain(
                inner
                    .into_iter()
                    .map(|l| (l, own.as_ref().unwrap_or(&written), true)),
            );
            for (literal, path, checked_only) in literals {
                let Some((schema, name)) = relation_literal(&literal) else {
                    continue;
                };
                let later = |s: &str| {
                    arrivals
                        .iter()
                        .find(|(at, r)| *at > here && r.name == name && r.schema == s)
                        .map(|(_, r)| r)
                };
                let reference = match (&schema, path) {
                    (Some(s), _) => later(s).map(|r| (r, Vec::new())),
                    // The path, in order, up to the first schema the name
                    // binds in: a relation the plan made before the
                    // expression binds it there, one made after is a
                    // reference, and the schemas ahead of it are the
                    // target's to answer for (see `LaterName`).
                    // Checked only: refused when no schema on the path holds
                    // the name by then, and one will later. The target is
                    // asked about every schema the plan does not fill later.
                    (None, Some(path)) if checked_only => {
                        let earlier = path.iter().any(|s| {
                            arrivals
                                .iter()
                                .any(|(at, r)| *at <= here && r.name == name && r.schema == *s)
                        });
                        let first = path.iter().find_map(|s| later(s));
                        first.filter(|_| !earlier).map(|r| {
                            // A schema whose later arrival is a generated
                            // name may hold it now as well (#1640 review).
                            let asked = path
                                .iter()
                                .filter(|s| later(s).is_none_or(|r| generated.contains(r)))
                                .cloned();
                            (r, asked.collect())
                        })
                    }
                    (None, Some(path)) => {
                        let mut hit = None;
                        for (k, s) in path.iter().enumerate() {
                            if arrivals
                                .iter()
                                .any(|(at, r)| *at <= here && r.name == name && r.schema == *s)
                            {
                                break;
                            }
                            if let Some(r) = later(s) {
                                hit = Some((r, path[..k].to_vec()));
                                break;
                            }
                        }
                        hit
                    }
                    // A path the scan cannot read: an arrival of that name
                    // in any schema may be the one, so it is read as one.
                    (None, None) => arrivals
                        .iter()
                        .find(|(at, r)| *at > here && r.name == name)
                        .map(|(_, r)| (r, vec!["pg_catalog".to_owned()])),
                };
                if let Some((relation, mut searched)) = reference {
                    // A generated name may be held in its own schema now,
                    // and then the key's index takes a numbered one and the
                    // literal names what holds it: the target says which.
                    if generated.contains(relation) && !searched.contains(&relation.schema) {
                        searched.push(relation.schema.clone());
                    }
                    found.push(LaterName {
                        what: format!(
                            "{whose} names {relation}, which the plan creates after it",
                            relation = relation.shown()
                        ),
                        searched,
                        name,
                    });
                }
            }
        }
    }
    found
}

/// A word of a routine's header.
struct HeaderWord {
    /// The offset it ends at, which is the definition's.
    end: usize,
    /// A quoted identifier decoded, the rest folded.
    text: String,
    quoted: bool,
}

impl HeaderWord {
    /// Whether this is the keyword `kw`, which a quoted identifier never is.
    fn is(&self, kw: &str) -> bool {
        !self.quoted && self.text == kw
    }
}

/// A routine header's depth-zero words, with the offsets they end at, which
/// are the definition's: `header` blanks byte for byte. A parameter or a
/// return column is at depth one. Where the header ends is
/// [`routine_header`]'s to say.
fn header_words(definition: &str, dialect: &dyn Dialect) -> Vec<HeaderWord> {
    let header = dialect.lexicon().header(definition);
    let word = dialect.lexicon().identifier_continues;
    let mut words: Vec<HeaderWord> = Vec::new();
    let mut depth = 0usize;
    let mut chars = header.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        match c {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            '"' => {
                let mut name = String::new();
                let mut end = header.len();
                while let Some((i, c)) = chars.next() {
                    if c == '"' {
                        if chars.peek().map(|(_, n)| *n) == Some('"') {
                            name.push('"');
                            chars.next();
                        } else {
                            end = i + 1;
                            break;
                        }
                    } else {
                        name.push(c);
                    }
                }
                if depth == 0 {
                    words.push(HeaderWord {
                        end,
                        text: name,
                        quoted: true,
                    });
                }
            }
            c if word(c) => {
                let mut end = at + c.len_utf8();
                while let Some((i, c)) = chars.peek().copied() {
                    if !word(c) {
                        break;
                    }
                    end = i + c.len_utf8();
                    chars.next();
                }
                if depth == 0 {
                    let w = dialect.fold_ident(&header[at..end]).into_owned();
                    words.push(HeaderWord {
                        end,
                        text: w,
                        quoted: false,
                    });
                }
            }
            _ => {}
        }
    }
    words
}

/// What [`names_a_later_relation`] reads from a routine's header.
struct RoutineHeader {
    /// Its own `SET search_path`: `Some(None)` when it sets none,
    /// `Some(Some(schemas))` in order, and `None` when the clause is not in a
    /// form the scan reads, which the caller reads as any schema (#1604).
    path: Option<Option<Vec<String>>>,
    /// Its string body, the literal after its `AS`: the only literal whose
    /// own literals the engine analyses as it creates the routine. An atomic
    /// body has none.
    body: Option<String>,
    /// Whether a clause could not be read, so that where the header ends,
    /// and so which literal is the body, is not known.
    unsure: bool,
}

/// A routine's header, read clause by clause from the start (#1604).
///
/// Two spellings of `SET search_path` are read: the one
/// `pg_get_functiondef` writes, and so `pull` declares, one single-quoted
/// literal per schema (`TO 'a', 'b'`); and plain or double-quoted
/// identifiers. Anything else, a dollar-quoted argument, an escape string,
/// `FROM CURRENT`, `"$user"`, a comment, is unread: it costs a second plan
/// where the body names a relation the plan makes later, never a failed
/// apply. Measured on 18: the last of two clauses is the one stored, and each
/// quoted argument is one schema, `TO 'a,b'` the schema `a,b`.
///
/// Each `SET` clause's value list is consumed to its end, so a schema or a
/// value named `set`, `begin` or `return` is an entry, never a clause or a
/// body. The body is the string after `AS`, which clauses may follow, or
/// starts at `RETURN` or `BEGIN ATOMIC`, which comes last.
fn routine_header(definition: &str, dialect: &dyn Dialect) -> RoutineHeader {
    let words = header_words(definition, dialect);
    let mut header = RoutineHeader {
        path: Some(None),
        body: None,
        unsure: false,
    };
    let mut from = 0;
    let mut k = 0;
    while let Some(w) = words.get(k) {
        k += 1;
        if w.end <= from {
            continue;
        }
        // Clauses may follow a string body, `SET search_path` among them,
        // and the engine applies them all; the body itself is blanked, so
        // the walk goes on past it (#1599 review).
        if w.is("as") {
            if header.body.is_none() {
                header.body = definition
                    .get(w.end..)
                    .and_then(|rest| dialect.lexicon().string_literals(rest).into_iter().next());
            }
            continue;
        }
        if w.is("return") || (w.is("begin") && words.get(k).is_some_and(|n| n.is("atomic"))) {
            break;
        }
        if !w.is("set") {
            continue;
        }
        let Some(name) = words.get(k) else {
            break;
        };
        k += 1;
        // A setting's name matches in any case, quoted or not.
        let search = name.text.eq_ignore_ascii_case("search_path");
        match setting_value(definition, name.end, dialect, search) {
            Some((values, end)) => {
                if search {
                    header.path = Some(Some(values));
                }
                from = end;
            }
            None => {
                if search {
                    header.path = None;
                }
                header.unsure = true;
                from = name.end;
            }
        }
    }
    header
}

/// The value list of a `SET` clause whose name ends at `after`, and the
/// offset it ends at; `None` when it is not in a form [`routine_header`]
/// reads. A `search_path` list holds schemas, folded as the engine folds
/// them; any other setting's entries are only stepped over.
fn setting_value(
    definition: &str,
    after: usize,
    dialect: &dyn Dialect,
    search: bool,
) -> Option<(Vec<String>, usize)> {
    // The engine's own lexis throughout (#1599 review): what continues an
    // identifier, how an unquoted one folds, and the white space between
    // tokens, so a name reads here as the engine reads it.
    let word = dialect.lexicon().identifier_continues;
    fn skip(s: &str) -> &str {
        s.trim_start_matches(is_input_space)
    }
    let rest = skip(definition.get(after..)?);
    let rest = if let Some(r) = rest.strip_prefix('=') {
        r
    } else if rest.get(..2).is_some_and(|w| w.eq_ignore_ascii_case("to"))
        && !rest[2..].starts_with(word)
    {
        &rest[2..]
    } else {
        return None;
    };
    let mut values = Vec::new();
    let mut rest = skip(rest);
    loop {
        // Each part, and the bytes it takes.
        let (value, len) = if let Some(r) = rest.strip_prefix('\'') {
            quoted_part(r, '\'').map(|(v, n)| (v, n + 1))?
        } else if let Some(r) = rest.strip_prefix('"') {
            quoted_part(r, '"').map(|(v, n)| (v, n + 1))?
        } else if !search {
            // Another setting's bare value (`64MB`, `-1`, `on`) runs to a
            // separator.
            let len = rest
                .find(|c: char| is_input_space(c) || c == ',')
                .unwrap_or(rest.len());
            if len == 0 {
                return None;
            }
            (rest[..len].to_owned(), len)
        } else {
            let len = rest.find(|c: char| !word(c)).unwrap_or(rest.len());
            let w = dialect.fold_ident(&rest[..len]).into_owned();
            // A word glued to anything but a separator is a form this scan
            // does not read: `E'…'`, `U&"…"`.
            let glued = rest[len..]
                .chars()
                .next()
                .is_some_and(|c| !is_input_space(c) && c != ',');
            // A plain identifier only: one starting with a digit or holding
            // a `$`, a dollar-quoted `$$other$$` among them, is a form this
            // scan does not read (#1604).
            let plain = rest[..len]
                .chars()
                .next()
                .is_some_and(|c| c.is_alphabetic() || c == '_' || !c.is_ascii())
                && !rest[..len].contains('$');
            if !plain || w == "from" || w == "default" || glued {
                return None;
            }
            (w, len)
        };
        // `$user` is a schema named for whichever role runs the body.
        if search && value == "$user" {
            return None;
        }
        values.push(value);
        rest = skip(&rest[len..]);
        match rest.strip_prefix(',') {
            Some(r) => rest = skip(r),
            // The list ends at the header's end or at the next clause's
            // keyword. Anything else, a comment among them, is a form this
            // scan does not read, never the end of a shorter list.
            None if rest.is_empty() || rest.starts_with(word) => {
                return Some((values, definition.len() - rest.len()));
            }
            None => return None,
        }
    }
}

/// The contents of a part quoted with `quote`, a doubled quote standing for
/// itself, and the byte length of the part after its opening quote; `None`
/// when it never closes.
fn quoted_part(after_open: &str, quote: char) -> Option<(String, usize)> {
    let mut value = String::new();
    let mut chars = after_open.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        if c != quote {
            value.push(c);
        } else if chars.peek().map(|(_, n)| *n) == Some(quote) {
            value.push(quote);
            chars.next();
        } else {
            return Some((value, at + 1));
        }
    }
    None
}

/// A literal [`names_a_later_relation`] reads as a relation the plan creates
/// later. An unqualified one may instead resolve to a relation of that name
/// in `pg_catalog`, which is searched ahead of the write path; the target
/// says whether it does, and only a name that resolves nowhere is refused
/// ([`later_relation_refusal`]).
///
/// The arrival's own schema is never asked. A relation of that name there
/// now is one the plan must remove before its create, or the create fails;
/// removed before the expression, the expression fails, and removed after
/// it, the removal does, because the expression depends on what it bound
/// (measured on 18: `cannot drop index app.ix_new because other objects
/// depend on it`). So finding it there exempts nothing (#1589 review).
///
/// Except under a name the engine generates, an unnamed key's index's: one
/// held now makes the engine number the index instead, and the literal names
/// what holds it. So that schema is asked too (#1619).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LaterName {
    pub(crate) what: String,
    /// The schemas ahead of the arrival's that the lookup searches, in order.
    pub(crate) searched: Vec<String>,
    pub(crate) name: String,
}

/// The refusal for the names that resolve nowhere on the target now.
pub(crate) fn later_relation_refusal(names: &[LaterName]) -> Result<(), String> {
    if names.is_empty() {
        return Ok(());
    }
    let found: Vec<&str> = names.iter().map(|n| n.what.as_str()).collect();
    Err(format!(
        "an expression names a relation this plan creates later, and PostgreSQL resolves the \
         name when the expression is created:\n  {}\nDeploy the relation first: leave the \
         expression out of this revision, apply it, then add the expression in a second plan",
        found.join("\n  ")
    ))
}

/// Where in its change's statements a relation arrives or an expression is
/// set (#1592). Every change but a new table is one statement, whose relation
/// arrives after the statement's own expressions.
///
/// A new table follows the PostgreSQL emitter (`create_table`), measured on
/// 18:
/// - Its defaults and generation expressions see the table itself, but no
///   index of it, the inline primary key's included: that index is built at
///   the end of the `CREATE TABLE`, after they are resolved. A partition's
///   own defaults, set right after its `CREATE`, see the same.
/// - Its checks are added after its primary key and unique constraints.
/// - Its indexes are created last, one by one in name order, and each one's
///   expression and filter see only those before it.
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

/// The `n`th name PostgreSQL tries for the index of `table`'s unnamed primary
/// key, where every server encoding gives the same one: `<table>_pkey`, then
/// `_pkey1`, `_pkey2`…, the table's part cut to fit 63 bytes each time
/// (`pbps_pg::implicit_primary_key_fallback`, measured on 16 and 18, #1619,
/// #1645). The engine takes the first one no relation of the schema, a
/// composite type's included, and no constraint in it holds.
///
/// The cut counts bytes of the database's encoding, as `regclass` input does
/// (#1627 review). So past the limit, the name is told only when the part kept
/// is ASCII; otherwise there is none, and a literal naming it can be missed,
/// the failed apply DEC-1576.1 accepts, but never refused wrongly.
fn key_candidate(table: &str, n: u32) -> Option<String> {
    let suffix = if n == 0 {
        "_pkey".len()
    } else {
        "_pkey".len() + n.to_string().len()
    };
    // Every byte the cut may keep is ASCII, so it falls at the same place in
    // every encoding; a UTF-8 cut short of a wider character would not
    // (#1729 review).
    let room = pbps_pg::MAX_IDENT_BYTES - suffix;
    (table.len() <= room || table.as_bytes()[..room].is_ascii())
        .then(|| pbps_pg::implicit_primary_key_fallback(table, n))
}

/// The `(schema, prefix)` every name [`key_candidate`] may try for each of
/// the plan's unnamed keys starts with, which a connected plan reads the
/// target's [`KeyNameHolder`]s by, in the key's schema and in each schema the
/// plan moves a table into it from. Empty when the plan sets no unnamed key.
pub(crate) fn key_name_prefixes(cs: &ChangeSet) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for p in &cs.changes {
        for (_, brought) in relations_brought(&p.change) {
            let Brought::Key(table) = brought else {
                continue;
            };
            // The first name and one far past any count a schema holds:
            // what they share is the part the table keeps at every cut.
            // Read whatever the cut, as a candidate past it that cannot be
            // told still leaves the ones before it to be told right.
            let first = pbps_pg::implicit_primary_key_fallback(&table.name, 0);
            let far = pbps_pg::implicit_primary_key_fallback(&table.name, 999_999_999);
            let mut shared = first
                .bytes()
                .zip(far.bytes())
                .take_while(|(a, b)| a == b)
                .count();
            while !first.is_char_boundary(shared) {
                shared -= 1;
            }
            // The key's schema, and each one a table moves into it from,
            // directly or through another, which brings the names it holds
            // along.
            let mut schemas = vec![table.schema.clone()];
            let mut k = 0;
            while let Some(into) = schemas.get(k).cloned() {
                k += 1;
                for p in &cs.changes {
                    if let Change::Table(TableChange::RenameTable { from, to, .. }) = &p.change
                        && to.schema == into
                        && !schemas.contains(&from.schema)
                    {
                        schemas.push(from.schema.clone());
                    }
                }
            }
            for schema in schemas {
                let prefix = (schema, first[..shared].to_owned());
                if !out.contains(&prefix) {
                    out.push(prefix);
                }
            }
        }
    }
    out
}

/// The names the plan's unnamed keys' indexes arrive under, and whether they
/// are told rather than guessed (#1645, DEC-1645.1).
///
/// With the target's `holders`, the plan is replayed change by change from
/// them ([`replay`]): each holder is followed where the plan's renames move
/// it and dropped where the plan drops it, so a drop or a move counts at the
/// change it runs at and against the holder as it is then (#1729 review).
/// Before each key, the holders still there count, as do an earlier arrival,
/// an earlier constraint and an earlier key's index, and the key takes the
/// first candidate free, as the engine does when the statement runs
/// (measured on 16 and 18: a holder dropped earlier in the transaction frees
/// the name). A holder the replay cannot tell is freed is kept: the key is
/// then read as numbered where the engine may not number it, which can miss
/// a reference, the failed apply DEC-1576.1 accepts; reading it freed could
/// refuse a valid plan.
///
/// Offline, each key's index arrives under `<table>_pkey`, and whether a
/// relation holds that now is the target's to answer.
///
/// Either way, a name the plan declares for a relation anywhere is that
/// relation's, and the key's index is read as numbered past it.
fn key_arrivals(
    cs: &ChangeSet,
    dialect: &dyn Dialect,
    mut keys: Vec<Arrival>,
    named: &[Arrival],
    holders: Option<&[KeyNameHolder]>,
    baseline: &Schema,
) -> (Vec<Arrival>, bool) {
    keys.sort_by_key(|(at, _)| *at);
    let in_schema = |table: &TableName, name: String| TableName::new(table.schema.clone(), name);
    let mut out: Vec<Arrival> = Vec::new();
    let Some(holders) = holders else {
        // Only the first of two keys generating one name holds it: two
        // tables sharing their first 58 bytes cut to the same `_pkey`
        // (#1640 review).
        for (at, table) in keys {
            let Some(name) = key_candidate(&table.name, 0) else {
                continue;
            };
            let r = in_schema(&table, name);
            if !named.iter().any(|(_, n)| *n == r) && !out.iter().any(|(_, o)| *o == r) {
                out.push((at, r));
            }
        }
        return (out, false);
    };
    // A constraint's name holds a key's candidate in its schema too, so one
    // an earlier change adds counts as an arrival.
    let constraints: Vec<(usize, TableName)> = cs
        .changes
        .iter()
        .enumerate()
        .flat_map(|(j, p)| {
            constraints_added(&p.change)
                .into_iter()
                .map(move |c| (j, c))
        })
        .collect();
    let mut present: Vec<KeyNameHolder> = holders.to_vec();
    let mut clones = KeyTriggerClones::of(baseline, dialect, holders);
    let mut keys = keys.into_iter().peekable();
    for (j, p) in cs.changes.iter().enumerate() {
        // A change's drop runs ahead of what the same change creates: a key
        // replaced in one change frees its index's name for the new one.
        replay(&mut present, &p.change);
        clones.replay(&mut present, &p.change, dialect);
        while let Some((at, table)) = keys.next_if(|(at, _)| at.0 == j) {
            let held = |r: &TableName, out: &[Arrival]| {
                named.iter().any(|(_, n)| n == r)
                    || out.iter().any(|(_, o)| o == r)
                    || constraints.iter().any(|(k, c)| *k < at.0 && c == r)
                    || present.iter().any(|h| h.name == *r)
            };
            let mut n = 0u32;
            while let Some(name) = key_candidate(&table.name, n) {
                let r = in_schema(&table, name);
                if !held(&r, &out) {
                    out.push((at, r));
                    break;
                }
                n += 1;
            }
        }
    }
    (out, true)
}

/// Applies one change to the holders `present` before it: drops what it
/// drops, and moves and renames what it moves.
///
/// Each holder is followed by its name and its owner's name as they are at
/// that point of the plan, so a change matches it by the name the change
/// carries: one emitted before a rename names the table as it was, one after
/// it as it is (`rename_order` emits either). A relation and a constraint of
/// one name are told apart: a check and an index of one name on one table
/// are two holders, and dropping one leaves the other (measured on 16 and
/// 18). Anything else, a dropped column's indexes among them, is kept (see
/// [`key_arrivals`]).
#[allow(clippy::wildcard_enum_match_arm)]
fn replay(present: &mut Vec<KeyNameHolder>, change: &Change) {
    let owned = |h: &KeyNameHolder, t: &TableName| h.owner.as_ref() == Some(t);
    match change {
        // A table moved to another schema takes its indexes and constraints
        // along under their names (measured on 16 and 18, #1729 review).
        Change::Table(TableChange::RenameTable { from, to, .. }) => {
            for h in present.iter_mut() {
                if !h.constraint && h.name == *from {
                    h.name = to.clone();
                }
                if owned(h, from) {
                    h.owner = Some(to.clone());
                    h.name.schema.clone_from(&to.schema);
                }
                if let Some(ModuleId::Trigger { on, .. }) = &mut h.parent_trigger
                    && on == from
                {
                    *on = to.clone();
                }
            }
        }
        Change::Table(TableChange::DropTable { name, .. }) => {
            present.retain(|h| !(owned(h, name) || (!h.constraint && h.name == *name)
                || matches!(&h.parent_trigger, Some(ModuleId::Trigger { on, .. }) if on == name)));
        }
        // A unique constraint is its index and itself.
        Change::Constraint(ConstraintChange::DropUnique { table, name }) => {
            present.retain(|h| !(owned(h, table) && h.name.name == name.raw()));
        }
        Change::Index(IndexChange::DropIndex { table, name }) => {
            present.retain(|h| !(!h.constraint && owned(h, table) && h.name.name == name.raw()));
        }
        Change::Constraint(ConstraintChange::DropCheck { table, name })
        | Change::Constraint(ConstraintChange::DropForeignKey { table, name }) => {
            present.retain(|h| !(h.constraint && owned(h, table) && h.name.name == name.raw()));
        }
        Change::Constraint(ConstraintChange::SetPrimaryKey {
            table,
            from: Some(_),
            ..
        }) => present.retain(|h| !(owned(h, table) && h.primary_key)),
        Change::Module(ModuleChange::DropModule {
            id: ModuleId::Named(name),
            kind: ModuleKind::View,
        }) => present.retain(|h| !(!h.constraint && h.name == *name)),
        // A constraint trigger's row goes with the trigger, matched by the
        // trigger's own name, which a rename leaves apart from the row's
        // (#1738, #1752 review).
        Change::Module(ModuleChange::DropModule {
            id: id @ ModuleId::Trigger { on, name },
            ..
        })
        | Change::Module(ModuleChange::AlterModule {
            id: id @ ModuleId::Trigger { on, name },
            ..
        }) => present.retain(|h| {
            !(h.parent_trigger.as_ref() == Some(id)
                || (owned(h, on) && h.trigger.as_deref() == Some(name.as_str())))
        }),
        Change::Partition(PartitionChange::DetachPartition { table, .. }) => {
            present.retain(|h| !(owned(h, table) && h.parent_trigger.is_some()));
        }
        _ => {}
    }
}

/// The parent triggers and partitions standing at each replay position.
/// Catalog holders retain their actual companion names; only new clones
/// take the parent's current trigger name (DEC-2101.1).
struct KeyTriggerClones {
    parents: BTreeMap<TableName, TableName>,
    triggers: BTreeMap<(TableName, String), bool>,
}

impl KeyTriggerClones {
    fn of(baseline: &Schema, dialect: &dyn Dialect, holders: &[KeyNameHolder]) -> Self {
        let partitions = Partitions::of(baseline);
        let mut triggers = BTreeMap::new();
        for holder in holders {
            if holder.clones_to_partitions
                && let (Some(on), Some(name)) = (&holder.owner, &holder.trigger)
            {
                triggers.insert((on.clone(), name.clone()), true);
            }
        }
        // Declared definitions win over catalog facts, including an ordinary
        // trigger that replaces a catalog constraint trigger (DEC-2101.1).
        for (id, module) in &baseline.modules {
            if let ModuleId::Trigger { on, name } = id {
                let id = (on.clone(), name.clone());
                triggers.remove(&id);
                if dialect.declares_a_constraint(module) {
                    triggers.insert(id, dialect.clones_to_partitions(module));
                }
            }
        }
        Self {
            parents: baseline
                .tables
                .keys()
                .filter_map(|table| {
                    partitions
                        .parent(table)
                        .map(|parent| (table.clone(), parent.clone()))
                })
                .collect(),
            triggers,
        }
    }

    #[allow(clippy::wildcard_enum_match_arm)]
    fn replay(&mut self, present: &mut Vec<KeyNameHolder>, change: &Change, dialect: &dyn Dialect) {
        let holder =
            |on: &TableName, (parent, name): &(TableName, String), clone: bool| KeyNameHolder {
                name: TableName::new(&on.schema, name),
                owner: Some(on.clone()),
                primary_key: false,
                constraint: true,
                trigger: Some(name.clone()),
                clones_to_partitions: false,
                parent_trigger: clone.then(|| ModuleId::Trigger {
                    on: parent.clone(),
                    name: name.clone(),
                }),
            };
        match change {
            Change::Table(TableChange::RenameTable { from, to, .. }) => {
                self.parents = std::mem::take(&mut self.parents)
                    .into_iter()
                    .map(|(p, of)| {
                        (
                            if p == *from { to.clone() } else { p },
                            if of == *from { to.clone() } else { of },
                        )
                    })
                    .collect();
                self.triggers = std::mem::take(&mut self.triggers)
                    .into_iter()
                    .map(|((on, name), clones)| {
                        ((if on == *from { to.clone() } else { on }, name), clones)
                    })
                    .collect();
            }
            Change::Table(TableChange::DropTable { name, .. }) => {
                self.parents.retain(|p, of| p != name && of != name);
                self.triggers.retain(|(on, _), _| on != name);
            }
            Change::Partition(PartitionChange::DetachPartition { table, .. }) => {
                self.parents.remove(table);
            }
            Change::Module(ModuleChange::DropModule {
                id: ModuleId::Trigger { on, name },
                ..
            }) => {
                self.triggers.remove(&(on.clone(), name.clone()));
            }
            Change::Module(ModuleChange::CreateModule {
                id: ModuleId::Trigger { on, name },
                module,
            })
            | Change::Module(ModuleChange::AlterModule {
                id: ModuleId::Trigger { on, name },
                module,
            }) => {
                let id = (on.clone(), name.clone());
                self.triggers.remove(&id);
                if dialect.declares_a_constraint(module) {
                    let clones = dialect.clones_to_partitions(module);
                    self.triggers.insert(id.clone(), clones);
                    present.push(holder(on, &id, false));
                    if clones {
                        present.extend(
                            self.parents
                                .iter()
                                .filter(|(_, of)| *of == on)
                                .map(|(p, _)| holder(p, &id, true)),
                        );
                    }
                }
            }
            Change::Partition(PartitionChange::AttachPartition { table, parent, .. }) => {
                self.arrive(present, table, parent, &holder);
            }
            Change::Table(TableChange::CreateTable { name, table, .. }) => {
                if let Some(of) = &table.partition_of {
                    self.arrive(present, name, &of.parent, &holder);
                }
            }
            _ => {}
        }
    }

    fn arrive(
        &mut self,
        present: &mut Vec<KeyNameHolder>,
        table: &TableName,
        parent: &TableName,
        holder: &impl Fn(&TableName, &(TableName, String), bool) -> KeyNameHolder,
    ) {
        self.parents.insert(table.clone(), parent.clone());
        present.extend(
            self.triggers
                .iter()
                .filter(|(id, clones)| **clones && id.0 == *parent)
                .map(|(id, _)| holder(table, id, true)),
        );
    }
}

/// The constraints other than keys a change adds, by name in their table's
/// schema, which is the constraint's. Trigger companions instead follow
/// their module and partition lifetimes through `KeyTriggerClones`.
#[allow(clippy::wildcard_enum_match_arm)]
fn constraints_added(change: &Change) -> Vec<TableName> {
    let in_schema = |table: &TableName, name: &str| TableName::new(table.schema.clone(), name);
    match change {
        Change::Constraint(ConstraintChange::AddCheck { table, name, .. })
        | Change::Constraint(ConstraintChange::AddForeignKey { table, name, .. }) => {
            vec![in_schema(table, name.raw())]
        }
        Change::Table(TableChange::CreateTable { name, table, .. }) => table
            .checks
            .keys()
            .chain(table.foreign_keys.keys())
            .map(|n| in_schema(name, n.raw()))
            .collect(),
        _ => Vec::new(),
    }
}

/// A name, or an unnamed key's table, by the statement it arrives at
/// ([`Step`]).
type Arrival = ((usize, Step), TableName);

/// What a change brings into the relation namespace ([`relations_brought`]).
enum Brought {
    /// A relation under a name the plan declares.
    Named(TableName),
    /// The index of this table's unnamed primary key, whose name the engine
    /// chooses ([`key_arrivals`]).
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

/// The schema an expression a change creates is written in. Its write
/// `search_path` is that schema alone: the CLI's dialect configures no extras
/// (`dialect_for`), and `pg_catalog`, searched first, holds no relation a plan
/// creates. So an unqualified name can only reach an arrival there
/// (#1589 review).
#[allow(clippy::wildcard_enum_match_arm)]
fn expression_schema(change: &Change) -> Option<&str> {
    match change {
        Change::Table(TableChange::CreateTable { name: table, .. })
        | Change::Column(ColumnChange::AddColumn { table, .. })
        | Change::Constraint(ConstraintChange::AddCheck { table, .. })
        | Change::Index(IndexChange::AddIndex { table, .. }) => Some(&table.schema),
        Change::Column(ColumnChange::AlterColumnDefault { column, .. })
        | Change::Column(ColumnChange::AlterColumnExpression { column, .. }) => {
            Some(&column.table.schema)
        }
        // Its own under the partition's schema, its parent's taken back
        // under the parent's, as each is written (#1607 review).
        Change::Partition(PartitionChange::SetPartitionDefault {
            table, parent, to, ..
        }) => Some(if to.is_some() {
            &table.schema
        } else {
            &parent.schema
        }),
        // A module's body is written in its own schema, and a literal in it
        // that the engine casts as it creates the module, an atomic body's or
        // a view's, is bound then (#1599 review).
        Change::Module(ModuleChange::CreateModule { id, .. })
        | Change::Module(ModuleChange::AlterModule { id, .. }) => Some(id.schema()),
        _ => None,
    }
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
                        format!("check {n} on {name}", name = name.shown(), n = n.shown(),),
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
                        format!("index {n} on {name}", name = name.shown(), n = n.shown(),),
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
                name = name.shown(),
            ),
            constraint.expression.clone(),
        )],
        Change::Index(IndexChange::AddIndex {
            table, name, index, ..
        }) => vec![(
            format!(
                "index {name} on {table}",
                table = table.shown(),
                name = name.shown(),
            ),
            index_text(index),
        )],
        Change::Module(ModuleChange::CreateModule { id, module })
        | Change::Module(ModuleChange::AlterModule { id, module }) => {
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
    let limit = pbps_pg::MAX_IDENT_BYTES;
    if part.len() > limit && part.as_bytes()[..limit].is_ascii() {
        part.truncate(limit);
    }
    part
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
#[cfg(test)]
fn oracle_after_their_functions(
    cs: &mut PlanningPlan,
    deps: &ModuleDeps,
    partitions: &Partitions,
) -> Result<usize, String> {
    #[cfg(test)]
    let mut old = cs.changes().clone();
    #[cfg(test)]
    let expected = function_oracle::after_their_functions(&mut old, deps, partitions);
    let result = function_edges(cs, deps, partitions);
    #[cfg(test)]
    {
        assert_eq!(result, expected);
        split_oracle::same_plan(cs, &old, &pbps_pg::Postgres::new());
    }
    result
}

#[cfg(test)]
#[path = "dependents/function_oracle.rs"]
mod function_oracle;

#[allow(clippy::wildcard_enum_match_arm)]
#[cfg(test)]
fn function_edges(
    cs: &mut PlanningPlan,
    deps: &ModuleDeps,
    partitions: &Partitions,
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
        if pbps_diff::order::generated::is_part(p) {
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
                        .any(|text| pbps_pg::generated::may_call(text, name))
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
                .any(|&j| needs(window[i], window[j], deps, partitions))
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
    let mut schedule = pbps_diff::order::Schedule::new(cs.changes.len());
    let mut previous_free = None;
    for i in 0..n {
        let earlier: Vec<_> = if held.contains(&i) {
            (0..i).collect()
        } else {
            held.range(..i).copied().collect()
        };
        for j in earlier {
            if needs(window[i], window[j], deps, partitions) {
                let declared = window[i]
                    .module_id()
                    .zip(window[j].module_id())
                    .is_some_and(|(later, earlier)| {
                        deps.get(later).is_some_and(|d| d.contains(earlier))
                    });
                schedule.edge(
                    start + j,
                    start + i,
                    if declared {
                        Source::Declared
                    } else {
                        Source::Lexical
                    },
                    OrderReason::Structural,
                );
            }
        }
        if !held.contains(&i) {
            // Keep the free chain as edges. Keep is a refusal guard, not an
            // ordering constraint, and would not preserve this base order.
            if let Some(before) = previous_free {
                schedule.edge(before, start + i, Source::Lexical, OrderReason::Structural);
            }
            previous_free = Some(start + i);
        }
    }
    for (at, named) in &waits {
        for &create in named {
            schedule.edge(create, *at, Source::Lexical, OrderReason::Structural);
        }
    }
    #[cfg(test)]
    function_oracle::free_chain(&schedule, start, last, &held);
    // All edges stay inside the old window. Sink emits the unchanged prefix
    // first and the suffix last; only held steps can pass the free chain.
    let settled = schedule.settle(cs.clone()).map_err(|refusal| {
        if let pbps_diff::order::Refusal::Cycle { waiting, .. } = &refusal {
            let done: Vec<bool> = (start..=last).map(|at| !waiting.contains(&at)).collect();
            cycle(cs, start, &waits, &done, &window, deps, partitions)
        } else {
            refusal.describe(cs)
        }
    })?;
    *cs = settled.changes;
    Ok(waits.len())
}

/// Why [`after_their_functions`] found no order: the first column it could
/// not place, the functions it calls, and what may need the column.
#[allow(clippy::wildcard_enum_match_arm)]
#[cfg(test)]
fn cycle(
    cs: &ChangeSet,
    start: usize,
    waits: &BTreeMap<usize, Vec<usize>>,
    done: &[bool],
    window: &[&Change],
    deps: &ModuleDeps,
    partitions: &Partitions,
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
            !done[i] && start + i != at && needs(window[i], window[at - start], deps, partitions)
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
#[cfg(test)]
fn needs(later: &Change, earlier: &Change, deps: &ModuleDeps, partitions: &Partitions) -> bool {
    match earlier {
        Change::Column(ColumnChange::AddColumn { table, name, .. }) => match later {
            Change::Module(ModuleChange::CreateModule { id, module })
            | Change::Module(ModuleChange::AlterModule { id, module }) => partitions
                .holding(table)
                .any(|t| reads_column(id, &module.definition, t, name.raw())),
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
            other => names_column(other, table, name.raw(), partitions),
        },
        Change::Module(ModuleChange::CreateModule { id: before, .. })
        | Change::Module(ModuleChange::AlterModule { id: before, .. }) => match later {
            Change::Module(ModuleChange::CreateModule { id, module })
            | Change::Module(ModuleChange::AlterModule { id, module }) => {
                let named = before
                    .referenced_name()
                    .is_some_and(|n| pbps_pg::generated::may_call(&module.definition, &n.name));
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
            matches!(later, Change::Table(TableChange::CreateTable { table, .. }) if names_new_table(table, made))
        }
        other => match (later, other.table()) {
            (
                Change::Module(ModuleChange::CreateModule { id, module })
                | Change::Module(ModuleChange::AlterModule { id, module }),
                Some(t),
            ) => names_table(id, &module.definition, t),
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
#[cfg(test)]
fn names_new_table(table: &pbps_model::Table, made: &TableName) -> bool {
    let named = |text: &str| pbps_pg::Postgres::new().generation_names_table(text, made);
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
#[cfg(test)]
fn reads_column(id: &ModuleId, definition: &str, table: &TableName, column: &str) -> bool {
    pbps_pg::generated::may_read(definition, column) || names_table(id, definition, table)
}

/// Whether a module may name `table`: its definition holds the table's bare
/// name, or it is a trigger on it.
#[cfg(test)]
fn names_table(id: &ModuleId, definition: &str, table: &TableName) -> bool {
    id.attached_to()
        .is_some_and(|on| on.schema == table.schema && on.name == table.name)
        || pbps_pg::Postgres::new().generation_names_table(definition, table)
}

/// Whether a change of a table may name the new column `column` of `table`.
/// A change of another table names it only as a foreign key's target, or as
/// a new partition's own entry on its parent's column.
#[allow(clippy::wildcard_enum_match_arm)]
#[cfg(test)]
fn names_column(change: &Change, table: &TableName, column: &str, partitions: &Partitions) -> bool {
    let named = |text: &str| pbps_pg::generated::may_read(text, column);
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
#[cfg(test)]
fn touches(change: &Change, table: &TableName) -> bool {
    if pbps_diff::order::generated::needs_complete(change, table) {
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
#[cfg(test)]
fn released(
    cs: &ChangeSet,
    found: &BTreeMap<ModuleId, Vec<Dependent>>,
    partitions: &Partitions,
    view: &PhysicalSources<'_>,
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
            if let Some(i) = find(view, &parts, &d.holds, partitions, removes)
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
#[cfg(test)]
pub(crate) fn unaccounted(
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
            let removed_first = find(view, &parts, &d.holds, partitions, removes)
                .or_else(|| find(view, &parts, &d.holds, partitions, removes_with_its_owner))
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

#[cfg(test)]
fn weave(
    cs: &mut PlanningPlan,
    found: &BTreeMap<ModuleId, Vec<Dependent>>,
    declared: &Schema,
    sources: Sources<'_>,
    dialect: &dyn crate::certified_fixture::FixtureEmission,
) -> Result<usize, String> {
    let mut expected = cs.clone();
    let old = oracle_weave(&mut expected, found, declared, sources, dialect);
    let actual = pbps_diff::order::deployment::weave(
        cs,
        found,
        declared,
        pbps_diff::order::deployment::Sources {
            before: sources.before,
            after: sources.after,
        },
        dialect,
        &Default::default(),
    );
    assert_eq!(actual, old, "relocated weave refusal/count");
    if actual.is_ok() {
        // The frozen weave predates the `rebuilt` seal (DEC-2563.13), which
        // only marks how a step is validated: its SQL is the same as `rows`.
        // So the seal is compared away here, and pinned instead to the steps
        // it may sit on: a check added after the routine it calls.
        // A plan woven again carries the seal into both sides.
        let unsealed = |plan: &ChangeSet| {
            let mut plan = plan.clone();
            for p in &mut plan.changes {
                if p.strategy.revalidate == pbps_model::Revalidate::Rebuilt {
                    assert!(
                        matches!(
                            p.change,
                            Change::Constraint(ConstraintChange::AddCheck { .. })
                        ),
                        "{p:?}"
                    );
                    p.strategy.revalidate = pbps_model::Revalidate::Rows;
                }
            }
            plan
        };
        split_oracle::same_plan(
            &unsealed(cs.changes()),
            &unsealed(expected.changes()),
            dialect,
        );
    }
    actual
}

#[cfg(test)]
fn split_new_tables(
    cs: &mut PlanningPlan,
    ids: &[&IdsFile],
    deps: &ModuleDeps,
    dialect: &dyn crate::certified_fixture::FixtureEmission,
) -> Result<usize, String> {
    let mut expected = cs.clone();
    let old = oracle_split_new_tables(&mut expected, ids, deps, dialect);
    let actual = pbps_diff::order::deployment::split_new_tables(cs, ids, deps, dialect);
    assert_eq!(actual, old, "relocated split_new_tables refusal/count");
    if actual.is_ok() {
        split_oracle::same_plan(cs, &expected, dialect);
    }
    actual
}

#[cfg(test)]
fn before_its_partitions_indexes(
    cs: &mut PlanningPlan,
    declared: &Schema,
    dialect: &dyn crate::certified_fixture::FixtureEmission,
) -> Result<(), String> {
    let mut expected = cs.clone();
    let old = oracle_before_its_partitions_indexes(&mut expected, declared, dialect);
    let actual = pbps_diff::order::deployment::before_its_partitions_indexes(cs, declared, dialect);
    assert_eq!(
        actual, old,
        "relocated before_its_partitions_indexes refusal/count"
    );
    if actual.is_ok() {
        split_oracle::same_plan(cs, &expected, dialect);
    }
    actual
}

#[cfg(test)]
fn after_the_rows_that_leave(cs: &mut PlanningPlan, declared: &Schema) -> Result<(), String> {
    let mut expected = cs.clone();
    let old = oracle_after_the_rows_that_leave(&mut expected, declared);
    let actual = pbps_diff::order::deployment::after_the_rows_that_leave(cs, declared);
    assert_eq!(
        actual, old,
        "relocated after_the_rows_that_leave refusal/count"
    );
    if actual.is_ok() {
        split_oracle::same_plan(cs, &expected, &pbps_pg::Postgres::new());
    }
    actual
}

#[cfg(test)]
fn after_their_parents_defaults(
    cs: &mut PlanningPlan,
    declared: &Schema,
    ids: &[&IdsFile],
    dialect: &dyn crate::certified_fixture::FixtureEmission,
) -> Result<usize, String> {
    let mut expected = cs.clone();
    let old = oracle_after_their_parents_defaults(&mut expected, declared, ids, dialect);
    let actual =
        pbps_diff::order::deployment::after_their_parents_defaults(cs, declared, ids, dialect);
    assert_eq!(
        actual, old,
        "relocated after_their_parents_defaults refusal/count"
    );
    if actual.is_ok() {
        split_oracle::same_plan(cs, &expected, dialect);
    }
    actual
}

#[cfg(test)]
fn after_the_rebuilds(
    cs: &mut PlanningPlan,
    released: &BTreeSet<ColumnRef>,
    deps: &ModuleDeps,
    declared: &Schema,
    schedule: Schedule,
    dialect: &dyn crate::certified_fixture::FixtureEmission,
) -> Result<usize, String> {
    let mut expected = cs.clone();
    let old = oracle_after_the_rebuilds(
        &mut expected,
        released,
        deps,
        declared,
        schedule.clone(),
        dialect,
    );
    let actual = pbps_diff::order::deployment::after_the_rebuilds(
        cs, released, deps, declared, schedule, dialect,
    );
    assert_eq!(actual, old, "relocated after_the_rebuilds refusal/count");
    if actual.is_ok() {
        split_oracle::same_plan(cs, &expected, dialect);
    }
    actual
}

#[cfg(test)]
fn after_their_functions(
    cs: &mut PlanningPlan,
    deps: &ModuleDeps,
    partitions: &Partitions,
) -> Result<usize, String> {
    let mut expected = cs.clone();
    let old = oracle_after_their_functions(&mut expected, deps, partitions);
    let actual = pbps_diff::order::deployment::after_their_functions(
        cs,
        deps,
        partitions,
        &pbps_pg::Postgres::new(),
    );
    assert_eq!(actual, old, "relocated after_their_functions refusal/count");
    if actual.is_ok() {
        split_oracle::same_plan(cs, &expected, &pbps_pg::Postgres::new());
    }
    actual
}

#[cfg(test)]
mod fixture;
#[cfg(test)]
mod part_effect_tests;
#[cfg(test)]
mod physical_tests;

#[cfg(test)]
mod test_adapters;

#[cfg(test)]
mod tests {
    #[test]
    fn a_raw_qualified_row_type_matches_its_new_table_name() {
        let part = "a\nb\\c\u{200b}";
        let name = pbps_model::TableName::new("app", part);
        let mut table = pbps_model::Table::default();
        table.columns.insert(
            "value".into(),
            pbps_model::Column::new(pbps_model::ColumnType::simple(format!("app.{part}"))),
        );
        assert!(super::names_new_table(&table, &name));
        // A literal escape is a different type name from the raw character.
        table.columns["value"].ty = pbps_model::ColumnType::simple(r"app.a\nb\c\u{200b}");
        assert!(!super::names_new_table(&table, &name));
    }

    use super::fixture::{unaccounted, weave};
    use super::test_adapters::{
        after_the_rows_that_leave, after_their_parents_defaults, before_its_partitions_indexes,
        settle_public_execution, split_moving_defaults, take_public_execution,
    };
    use super::*;
    use pbps_model::ColumnChange;
    use pbps_model::ConstraintChange;
    use pbps_model::GrantChange;
    use pbps_model::IndexChange;
    use pbps_model::ModuleChange;
    use pbps_model::PartitionChange;
    use pbps_model::PolicyChange;
    use pbps_model::RoleChange;
    use pbps_model::RowChange;
    use pbps_model::TableChange;
    use pbps_model::TablePropertyChange;

    fn names_a_later_relation(
        cs: &ChangeSet,
        dialect: &dyn Dialect,
        holders: Option<&[KeyNameHolder]>,
    ) -> Vec<LaterName> {
        super::names_a_later_relation(cs, dialect, holders, &Schema::default())
    }

    use pbps_model::{CheckConstraint, Column, Module, Table, TableName, Uid, UidKind};

    fn split_new_tables(
        cs: &mut ChangeSet,
        ids: &[&IdsFile],
        dialect: &dyn crate::certified_fixture::FixtureEmission,
    ) -> Result<usize, String> {
        super::test_adapters::split_new_tables(cs, ids, &ModuleDeps::new(), dialect)
    }

    fn after_the_rebuilds(
        cs: &mut ChangeSet,
        released: &BTreeSet<ColumnRef>,
        deps: &ModuleDeps,
        declared: &Schema,
        dialect: &dyn crate::certified_fixture::FixtureEmission,
    ) -> Result<usize, String> {
        let schedule = Schedule::new(cs.changes.len());
        super::test_adapters::after_the_rebuilds(cs, released, deps, declared, schedule, dialect)
    }

    #[test]
    fn row_security_explicit_policy_removal_releases_a_routine_without_automatic_policy_rebuilds() {
        let root = id("app.gate()");
        let table = TableName::new("app", "t");
        let found = [(
            root.clone(),
            vec![Dependent {
                described: "policy gate_policy on table app.t".into(),
                holds: Holds::TablePart {
                    table: table.clone(),
                    part: Part::Policy("gate_policy".into()),
                },
            }],
        )]
        .into();
        let module = Module {
            kind: ModuleKind::Function,
            description: None,
            definition: "() RETURNS boolean LANGUAGE sql AS 'SELECT false'".into(),
            options: Default::default(),
        };
        let declared = Schema {
            tables: [(
                table.clone(),
                Table {
                    row_policies: [("gate_policy".into(), pbps_model::RowPolicy::default())].into(),
                    ..Default::default()
                },
            )]
            .into(),
            modules: [(root.clone(), module.clone())].into(),
            ..Default::default()
        };
        let mut changes = ChangeSet {
            changes: vec![
                Change::Module(ModuleChange::DropModule {
                    id: root.clone(),
                    kind: ModuleKind::Function,
                }),
                Change::Module(ModuleChange::CreateModule {
                    id: root,
                    module: Box::new(module),
                }),
                Change::Policy(PolicyChange::DropPolicy {
                    table: table.clone(),
                    name: "gate_policy".into(),
                    policy: pbps_model::RowPolicy::default(),
                }),
                Change::Policy(PolicyChange::CreatePolicy {
                    table,
                    name: "gate_policy".into(),
                    policy: pbps_model::RowPolicy::default(),
                    origin: pbps_model::RowSecurityOrigin::Standing,
                }),
            ]
            .into_iter()
            .map(PlannedChange::new)
            .collect(),
        };
        weave(
            &mut changes,
            &found,
            &declared,
            &[],
            &pbps_pg::Postgres::new(),
        )
        .unwrap();
        assert_eq!(changes.changes.len(), 4);
        assert!(matches!(
            changes.changes[0].change,
            Change::Policy(PolicyChange::DropPolicy { .. })
        ));
        assert!(matches!(
            changes.changes[3].change,
            Change::Policy(PolicyChange::CreatePolicy { .. })
        ));
        assert!(unaccounted(&changes, &found, &Partitions::default()).is_empty());
        changes.changes.swap(0, 1);
        assert!(
            unaccounted(&changes, &found, &Partitions::default())
                .iter()
                .any(|e| e.contains("gate_policy"))
        );
    }

    #[test]
    fn policy_owner_teardown_precedes_routine_removal_and_replacement() {
        let root = id("app.gate()");
        let table = TableName::new("app", "t");
        let dependency = Dependent {
            described: "policy gate_policy on table app.t".into(),
            holds: Holds::TablePart {
                table: table.clone(),
                part: Part::Policy("gate_policy".into()),
            },
        };
        let found = [(root.clone(), vec![dependency])].into();
        for replace in [false, true] {
            let mut declared = Schema::default();
            let mut steps = vec![Change::Module(ModuleChange::DropModule {
                id: root.clone(),
                kind: ModuleKind::Function,
            })];
            if replace {
                let next = Module {
                    kind: ModuleKind::Function,
                    description: None,
                    definition: "() RETURNS boolean LANGUAGE sql AS 'SELECT false'".into(),
                    options: Default::default(),
                };
                declared.modules.insert(root.clone(), next.clone());
                steps.push(Change::Module(ModuleChange::CreateModule {
                    id: root.clone(),
                    module: Box::new(next),
                }));
            }
            steps.push(Change::Table(TableChange::DropTable {
                uid: "t_117200".parse().unwrap(),
                name: table.clone(),
                detach_from: None,
            }));
            let mut changes = ChangeSet {
                changes: steps.into_iter().map(PlannedChange::new).collect(),
            };
            let mut retained = changes.clone();
            retained.changes.pop();
            let refused = weave(&mut retained, &found, &declared, &[], &*pg()).unwrap_err();
            assert!(
                refused.contains("gate_policy") && refused.contains("explicitly remove or replace"),
                "{refused}"
            );
            assert_eq!(
                weave(&mut changes, &found, &declared, &[], &*pg()).unwrap(),
                0
            );
            assert!(matches!(
                &changes.changes[0].change,
                Change::Table(TableChange::DropTable { .. })
            ));
            assert!(matches!(
                &changes.changes[1].change,
                Change::Module(ModuleChange::DropModule { .. })
            ));
            if replace {
                assert!(matches!(
                    &changes.changes[2].change,
                    Change::Module(ModuleChange::CreateModule { .. })
                ));
            }
            assert!(unaccounted(&changes, &found, &Partitions::default()).is_empty());
        }
    }

    fn pg() -> Box<dyn crate::certified_fixture::FixtureEmission> {
        Box::new(pbps_pg::Postgres::new())
    }

    fn id(s: &str) -> ModuleId {
        s.parse().unwrap()
    }

    fn module(kind: ModuleKind, definition: &str) -> Module {
        Module {
            kind,
            description: None,
            definition: definition.into(),
            options: Default::default(),
        }
    }

    fn view(name: &str) -> Dependent {
        Dependent {
            described: format!("view {name}"),
            holds: Holds::Module(id(name)),
        }
    }

    fn part(part: Part, described: &str) -> Dependent {
        Dependent {
            described: described.into(),
            holds: Holds::TablePart {
                table: TableName::new("app", "t"),
                part,
            },
        }
    }

    /// A function `app.f(integer)`, a table whose check and default call it,
    /// and three views, each over the one before.
    fn declared() -> (Schema, IdsFile) {
        let mut s = Schema::default();
        s.modules.insert(
            id("app.f(integer)"),
            module(
                ModuleKind::Function,
                "(x integer) RETURNS integer LANGUAGE sql AS $$ SELECT x $$",
            ),
        );
        for (name, over) in [
            ("app.v0", "app.t"),
            ("app.v1", "app.v0"),
            ("app.v2", "app.v1"),
        ] {
            s.modules.insert(
                id(name),
                module(ModuleKind::View, &format!("SELECT id FROM {over}")),
            );
        }
        let mut t = Table::default();
        t.columns.insert(
            "id".into(),
            Column::new("integer".parse().unwrap()).not_null(),
        );
        let mut n = Column::new("integer".parse().unwrap());
        n.value_source = pbps_model::ValueSource::Default("app.f(1)".into());
        t.columns.insert("n".into(), n);
        t.checks.insert(
            "ck".into(),
            CheckConstraint {
                expression: "app.f(id) >= 0".into(),
            },
        );
        s.tables.insert(TableName::new("app", "t"), t);
        let mut ids = IdsFile::default();
        ids.columns.insert(
            Uid::derived(UidKind::Column, "app.t.n", 0),
            ColumnRef::new(TableName::new("app", "t"), "n"),
        );
        (s, ids)
    }

    /// `after_the_rebuilds` with no `depends_on:` edges, for an order it
    /// finds.
    fn rebuilds(cs: &mut ChangeSet, released: &BTreeSet<ColumnRef>) -> usize {
        split_moving_defaults(cs, &pbps_model::Schema::default(), pg().as_ref());
        after_the_rebuilds(
            cs,
            released,
            &ModuleDeps::new(),
            &pbps_model::Schema::default(),
            pg().as_ref(),
        )
        .unwrap()
    }

    fn plan(changes: Vec<Change>) -> ChangeSet {
        ChangeSet {
            changes: changes.into_iter().map(PlannedChange::new).collect(),
        }
    }

    // A test rendering: every other change prints as itself.
    #[allow(clippy::wildcard_enum_match_arm)]
    fn rendered(cs: &ChangeSet) -> Vec<String> {
        cs.changes
            .iter()
            .map(|p| match &p.change {
                Change::Module(ModuleChange::DropModule { id, .. }) => {
                    format!("drop {id}", id = id.shown())
                }
                Change::Module(ModuleChange::CreateModule { id, .. }) => {
                    format!("create {id}", id = id.shown())
                }
                Change::Module(ModuleChange::AlterModule { id, .. }) => {
                    format!("alter {id}", id = id.shown())
                }
                Change::Constraint(ConstraintChange::DropCheck { name, .. }) => format!(
                    "drop check {name}",
                    // Preserve raw comparison-label or fixture SQL bytes in test data.
                    name = name.raw(),
                ),
                Change::Constraint(ConstraintChange::AddCheck { name, .. }) => format!(
                    "add check {name}",
                    // Preserve raw comparison-label or fixture SQL bytes in test data.
                    name = name.raw(),
                ),
                Change::Column(ColumnChange::AlterColumnDefault { column, to, .. }) => {
                    format!("default {} -> {to:?}", column.name.shown())
                }
                Change::Partition(PartitionChange::SetPartitionDefault {
                    table,
                    column,
                    to,
                    fallback,
                    ..
                }) => format!(
                    "default {}.{column} -> {to:?} else {fallback:?}",
                    table.name,
                    column = column.shown(),
                ),
                other => format!("{other:?}"),
            })
            .collect()
    }

    /// #687: the `PUBLIC` decisions are set aside while the passes reorder
    /// and come back directly after their routine's last `CREATE` or
    /// `ALTER`. A decision on a routine the plan does not touch goes ahead of
    /// the roles and grants instead.
    #[test]
    #[allow(clippy::wildcard_enum_match_arm)]
    fn public_decisions_return_beside_their_routines_final_create() {
        let decision = |routine: &str| {
            Change::Permission(GrantChange::PublicExecution {
                routine: routine.parse().unwrap(),
                access: pbps_model::PublicAccess::Revoked,
                origin: pbps_model::RoutineOrigin::Created,
            })
        };
        let f = module(
            ModuleKind::Function,
            "(x integer) RETURNS integer LANGUAGE sql AS $$ SELECT x $$",
        );
        let create = |name: &str| {
            Change::Module(ModuleChange::CreateModule {
                id: id(name),
                module: Box::new(f.clone()),
            })
        };
        let role = Change::Role(RoleChange::CreateRole {
            uid: Uid::generate(UidKind::Role),
            name: "reader".into(),
        });
        let mut cs = plan(vec![
            create("app.f(integer)"),
            decision("app.f(integer)"),
            create("app.g(integer)"),
            decision("app.g(integer)"),
            decision("app.h(integer)"),
            role.clone(),
        ]);
        let decisions = take_public_execution(&mut cs);
        assert_eq!(decisions.len(), 3);
        assert!(cs.changes.iter().all(|p| !matches!(
            p.change,
            Change::Permission(GrantChange::PublicExecution { .. })
        )));
        // A pass moved `g` ahead of `f` and rebuilt `f` once more after it.
        cs.changes.swap(0, 1);
        cs.changes.insert(
            2,
            PlannedChange::new(Change::Module(ModuleChange::AlterModule {
                id: id("app.f(integer)"),
                module: Box::new(f.clone()),
            })),
        );
        settle_public_execution(&mut cs, decisions);
        let order: Vec<String> = cs
            .changes
            .iter()
            .map(|p| match &p.change {
                Change::Permission(GrantChange::PublicExecution { routine, .. }) => {
                    format!("public {routine}", routine = routine.shown())
                }
                Change::Role(RoleChange::CreateRole { name, .. }) => format!(
                    "role {name}",
                    // Preserve the original spelling in this SQL or comparison fixture.
                    name = name.raw(),
                ),
                other => rendered(&ChangeSet {
                    changes: vec![PlannedChange::new(other.clone())],
                })
                .remove(0),
            })
            .collect();
        assert_eq!(
            order,
            [
                "create app.g(integer)",
                "public app.g(integer)",
                "create app.f(integer)",
                "alter app.f(integer)",
                "public app.f(integer)",
                "public app.h(integer)",
                "role reader",
            ]
        );
    }

    fn alter(s: &Schema, name: &str) -> Change {
        Change::Module(ModuleChange::AlterModule {
            id: id(name),
            module: Box::new(s.modules[&id(name)].clone()),
        })
    }

    // A test rendering: every other change prints as `rendered` prints it.
    #[allow(clippy::wildcard_enum_match_arm)]
    fn names(cs: &ChangeSet) -> Vec<String> {
        cs.changes
            .iter()
            .map(|p| match &p.change {
                Change::Index(IndexChange::AddIndex { name, .. }) => format!(
                    "add index {name}",
                    // Preserve raw comparison-label or fixture SQL bytes in test data.
                    name = name.raw(),
                ),
                Change::Row(RowChange::InsertRow { .. }) => "insert".to_owned(),
                _ => rendered(&ChangeSet {
                    changes: vec![p.clone()],
                })
                .remove(0),
            })
            .collect()
    }

    fn add_check(name: &str) -> Change {
        check_of(name, "app.f(id) >= 0")
    }

    fn check_of(name: &str, expression: &str) -> Change {
        Change::Constraint(ConstraintChange::AddCheck {
            table: TableName::new("app", "t"),
            name: name.into(),
            constraint: CheckConstraint {
                expression: expression.into(),
            },
        })
    }

    fn add_index(name: &str, filter: Option<&str>) -> Change {
        Change::Index(IndexChange::AddIndex {
            table: TableName::new("app", "t"),
            name: name.into(),
            index: Box::new(pbps_model::Index {
                columns: vec![pbps_model::IndexColumn {
                    key: pbps_model::IndexKey::Column("id".into()),
                    descending: false,
                    opclass: None,
                    collation: None,
                    opclass_parameters: Default::default(),
                }],
                include: Vec::new(),
                unique: filter.is_none(),
                filter: filter.map(Into::into),
                method: Default::default(),
                storage_parameters: Default::default(),
                filegroup: None,
            }),
            clustered: false,
            rehearsal: None,
        })
    }

    fn set_default(table: &str) -> Change {
        default_of(table, "app.f(1)")
    }

    fn default_of(table: &str, to: &str) -> Change {
        Change::Column(ColumnChange::AlterColumnDefault {
            uid: Uid::derived(UidKind::Column, &format!("app.{table}.n"), 0),
            column: ColumnRef::new(TableName::new("app", table), "n"),
            from: None,
            to: Some(to.into()),
        })
    }

    /// #942: what the plan itself adds, in the differ's order ahead of the
    /// modules, goes after the last function the plan creates when it
    /// rebuilds one. Relative order is kept; an unfiltered unique index stays.
    #[test]
    fn additions_that_can_call_a_rebuilt_function_follow_its_create() {
        let (s, _) = declared();
        let mut cs = plan(vec![
            set_default("t"),
            add_check("ck_a"),
            add_index("ix_unique", None),
            add_index("ix_filtered", Some("app.f(id) > 0")),
            add_check("ck_b"),
            alter(&s, "app.f(integer)"),
            alter(&s, "app.v0"),
        ]);
        assert_eq!(rebuilds(&mut cs, &BTreeSet::new()), 4);
        assert_eq!(
            names(&cs),
            [
                "add index ix_unique",
                "alter app.f(integer)",
                "default n -> Some(\"app.f(1)\")",
                "add check ck_a",
                "add index ix_filtered",
                "add check ck_b",
                "alter app.v0",
            ]
        );
    }

    /// A generation expression binds the functions it calls, as a default
    /// does: a changed expression follows the rebuilt function's create, and
    /// so does a column added with one, since the function does not read the
    /// column (DEC-1168.1, DEC-1364.1). A column added without one stays.
    #[test]
    fn generation_expressions_follow_a_rebuilt_functions_create() {
        let (s, _) = declared();
        let t = TableName::new("app", "t");
        let mut generated = pbps_model::Column::new("integer".parse().unwrap());
        generated.value_source = pbps_model::ValueSource::Generated(pbps_model::Generated {
            expression: "app.f(id)".into(),
            stored: true,
        });
        let add = |name: &str, column: pbps_model::Column| {
            Change::Column(ColumnChange::AddColumn {
                uid: "c_a1b2c3".parse().unwrap(),
                table: t.clone(),
                name: name.into(),
                column: Box::new(column),
            })
        };
        let tighten = |column: &str| {
            Change::Column(ColumnChange::AlterColumnNullability {
                uid: "c_m3n4p5".parse().unwrap(),
                column: t.column(column),
                ty: "integer".parse().unwrap(),
                to_nullable: false,
                through_external_partitions: false,
                collation: None,
            })
        };
        let unique = |column: &str| {
            Change::Constraint(ConstraintChange::AddUnique {
                table: t.clone(),
                name: format!("uq_{column}").into(),
                constraint: pbps_model::UniqueConstraint {
                    columns: vec![column.into()],
                    storage_parameters: Default::default(),
                    filegroup: None,
                },
                clustered: false,
            })
        };
        let mut cs = plan(vec![
            Change::Column(ColumnChange::AlterColumnExpression {
                uid: "c_d4e5f6".parse().unwrap(),
                column: t.column("n"),
                from: "id * 2".into(),
                to: "app.f(id)".into(),
            }),
            // `n`'s new NOT NULL and key follow its expression; `other`'s stay.
            tighten("n"),
            tighten("other"),
            unique("n"),
            unique("other"),
            add("g", generated),
            add("plain", pbps_model::Column::new("integer".parse().unwrap())),
            alter(&s, "app.f(integer)"),
        ]);
        assert_eq!(rebuilds(&mut cs, &BTreeSet::new()), 4);
        let at =
            |f: &dyn Fn(&Change) -> bool| cs.changes.iter().position(|p| f(&p.change)).unwrap();
        let rebuilt = at(&|c| matches!(c, Change::Module(ModuleChange::AlterModule { .. })));
        let expression = at(&|c| {
            matches!(
                c,
                Change::Column(ColumnChange::AlterColumnExpression { .. })
            )
        });
        let generated_add = at(
            &|c| matches!(c, Change::Column(ColumnChange::AddColumn { name, .. }) if name.raw() == "g"),
        );
        let plain_add = at(
            &|c| matches!(c, Change::Column(ColumnChange::AddColumn { name, .. }) if name.raw() == "plain"),
        );
        assert!(rebuilt < expression, "{:?}", names(&cs));
        assert!(
            rebuilt < generated_add && plain_add < rebuilt,
            "{:?}",
            names(&cs)
        );
        let tightened = |name: &str| {
            at(
                &|c| matches!(c, Change::Column(ColumnChange::AlterColumnNullability { column, .. }) if column.name == name.into()),
            )
        };
        assert!(expression < tightened("n"), "{:?}", names(&cs));
        assert!(tightened("other") < rebuilt, "{:?}", names(&cs));
        let keyed = |name: &str| {
            at(
                &|c| matches!(c, Change::Constraint(ConstraintChange::AddUnique { name: n, .. }) if n.raw() == format!("uq_{name}")),
            )
        };
        assert!(expression < keyed("n"), "{:?}", names(&cs));
        assert!(keyed("other") < rebuilt, "{:?}", names(&cs));
    }

    /// An expression change that releases a generated column from a module
    /// this plan drops keeps its place, which `weave` put the drop after, even
    /// with a function created later: moved past the creates, it would follow
    /// the drop the engine refuses without it (DEC-1168.1). One that releases
    /// nothing still follows the rebuilt function.
    #[test]
    fn a_releasing_expression_change_stays_ahead_of_the_drop() {
        let (s, _) = declared();
        let t = TableName::new("app", "t");
        let recompute = |column: &str, to: &str| {
            Change::Column(ColumnChange::AlterColumnExpression {
                uid: "c_d4e5f6".parse().unwrap(),
                column: t.column(column),
                from: "app.f(id)".into(),
                to: to.into(),
            })
        };
        let mut cs = plan(vec![
            recompute("n", "id * 2"),
            recompute("other", "app.f(id) * 2"),
            alter(&s, "app.f(integer)"),
        ]);
        let released = BTreeSet::from([t.column("n")]);
        assert_eq!(rebuilds(&mut cs, &released), 1);
        let at = |name: &str| {
            cs.changes
                .iter()
                .position(|p| matches!(&p.change, Change::Column(ColumnChange::AlterColumnExpression { column, .. }) if column.name == name.into()))
                .unwrap()
        };
        let rebuilt = cs
            .changes
            .iter()
            .position(|p| matches!(p.change, Change::Module(ModuleChange::AlterModule { .. })))
            .unwrap();
        assert!(
            at("n") < rebuilt && rebuilt < at("other"),
            "{:?}",
            names(&cs)
        );
    }

    /// #1024: a procedure that becomes a function is dropped as a procedure
    /// and created as a function, and what calls the new function follows its
    /// create. #1047: the reverse still counts, for another function the same
    /// revision creates.
    #[test]
    fn a_routine_changing_kind_to_or_from_a_function_counts_as_a_function_rebuild() {
        let routine = id("app.f(integer)");
        let as_kind = |kind| {
            Box::new(module(
                kind,
                "(x integer) RETURNS integer LANGUAGE sql AS $$ SELECT x $$",
            ))
        };
        let mut cs = plan(vec![
            Change::Module(ModuleChange::DropModule {
                id: routine.clone(),
                kind: ModuleKind::Procedure,
            }),
            add_check("ck"),
            Change::Module(ModuleChange::CreateModule {
                id: routine.clone(),
                module: as_kind(ModuleKind::Function),
            }),
        ]);
        assert_eq!(rebuilds(&mut cs, &BTreeSet::new()), 1);
        assert_eq!(
            names(&cs),
            [
                "drop app.f(integer)",
                "create app.f(integer)",
                "add check ck"
            ]
        );

        // #1047: a function that becomes a procedure, beside a new function
        // `g` the check calls. The check follows `g`'s create.
        let mut cs = plan(vec![
            Change::Module(ModuleChange::DropModule {
                id: routine.clone(),
                kind: ModuleKind::Function,
            }),
            check_of("ck", "app.g(id) >= 0"),
            Change::Module(ModuleChange::CreateModule {
                id: routine.clone(),
                module: as_kind(ModuleKind::Procedure),
            }),
            Change::Module(ModuleChange::CreateModule {
                id: id("app.g(integer)"),
                module: as_kind(ModuleKind::Function),
            }),
        ]);
        assert_eq!(rebuilds(&mut cs, &BTreeSet::new()), 1);
        assert_eq!(
            names(&cs),
            [
                "drop app.f(integer)",
                "create app.f(integer)",
                "create app.g(integer)",
                "add check ck"
            ]
        );

        // Negative: a procedure rebuilt as a procedure is no function
        // rebuild, and a check beside it stays where the differ put it.
        let mut cs = plan(vec![
            Change::Module(ModuleChange::DropModule {
                id: routine.clone(),
                kind: ModuleKind::Procedure,
            }),
            add_check("ck"),
            Change::Module(ModuleChange::CreateModule {
                id: routine,
                module: as_kind(ModuleKind::Procedure),
            }),
        ]);
        let before = names(&cs);
        assert_eq!(rebuilds(&mut cs, &BTreeSet::new()), 0);
        assert_eq!(names(&cs), before);
    }

    /// #1027: a table the plan creates ahead of a rebuilt function is split
    /// into the table and its expression-bearing parts, which then follow the
    /// function. An unfiltered index stays in the table; a table whose rows
    /// the plan writes keeps its default; no rebuild splits nothing.
    #[test]
    fn a_new_tables_expressions_are_split_out_to_follow_a_rebuilt_function() {
        let (s, _) = declared();
        let n = TableName::new("app", "n");
        let mut t = Table::default();
        t.columns.insert(
            "id".into(),
            Column::new("integer".parse().unwrap()).not_null(),
        );
        let mut v = Column::new("integer".parse().unwrap());
        v.value_source = pbps_model::ValueSource::Default("app.f(1)".into());
        t.columns.insert("v".into(), v);
        t.checks.insert(
            "ck_n".into(),
            CheckConstraint {
                expression: "app.f(id) >= 0".into(),
            },
        );
        for (name, filter) in [("ix_f", Some("app.f(id) > 0")), ("ix_u", None)] {
            t.indexes.insert(
                name.into(),
                pbps_model::Index {
                    columns: vec![pbps_model::IndexColumn {
                        key: pbps_model::IndexKey::Column("id".into()),
                        descending: false,
                        opclass: None,
                        collation: None,
                        opclass_parameters: Default::default(),
                    }],
                    include: Vec::new(),
                    unique: filter.is_none(),
                    filter: filter.map(Into::into),
                    method: Default::default(),
                    storage_parameters: Default::default(),
                    filegroup: None,
                },
            );
        }
        let mut ids = IdsFile::default();
        ids.columns.insert(
            Uid::derived(UidKind::Column, "app.n.v", 0),
            ColumnRef::new(n.clone(), "v"),
        );
        let create = Change::Table(TableChange::CreateTable {
            uid: Uid::derived(UidKind::Table, "app.n", 0),
            name: n.clone(),
            table: Box::new(t.clone()),
            beside_default: None,
            moves_at_most: None,
        });
        #[allow(clippy::wildcard_enum_match_arm)]
        let table_of = |cs: &ChangeSet| match &cs.changes[0].change {
            Change::Table(TableChange::CreateTable { table, .. }) => (**table).clone(),
            other => panic!("{other:?}"),
        };

        let mut cs = plan(vec![create.clone(), alter(&s, "app.f(integer)")]);
        assert_eq!(split_new_tables(&mut cs, &[&ids], pg().as_ref()), Ok(3));
        let left = table_of(&cs);
        assert!(left.checks.is_empty());
        assert_eq!(
            left.indexes
                .keys()
                .map(pbps_model::ObjectLocalName::raw)
                .collect::<Vec<_>>(),
            ["ix_u"]
        );
        assert_eq!(
            left.columns["v"].value_source,
            pbps_model::ValueSource::None
        );
        assert_eq!(rebuilds(&mut cs, &BTreeSet::new()), 3);
        assert_eq!(
            names(&cs)[1..],
            [
                "alter app.f(integer)",
                "add check ck_n",
                "add index ix_f",
                "default v -> Some(\"app.f(1)\")",
            ]
        );

        // As a partitioned parent with a new partition declaring its own
        // default on `v`: the parent's, set after the function, overwrites
        // it, so the partition's own is set again right after (#1588). One
        // overriding another column needs nothing.
        let mut parent = t.clone();
        parent.partition_by = Some(pbps_model::PartitionBy {
            external: false,
            columns: vec!["id".into()],
            strategy: Default::default(),
        });
        let p1 = TableName::new("app", "n_1");
        let partition = |column: &str| Table {
            partition_of: Some(pbps_model::PartitionOf {
                parent: n.clone(),
                bound: pbps_model::PartitionBound::Default,
                columns: [(
                    column.into(),
                    pbps_model::PartitionColumn {
                        default: Some("7".into()),
                        not_null: false,
                    },
                )]
                .into(),
            }),
            ..Table::default()
        };
        let mut ids = ids.clone();
        ids.tables
            .insert(Uid::derived(UidKind::Table, "app.n_1", 0), p1.clone());
        for (column, again) in [("v", true), ("id", false)] {
            let declared = Schema {
                tables: [(n.clone(), parent.clone()), (p1.clone(), partition(column))].into(),
                ..Schema::default()
            };
            let mut cs = plan(vec![
                Change::Table(TableChange::CreateTable {
                    uid: Uid::derived(UidKind::Table, "app.n", 0),
                    name: n.clone(),
                    table: Box::new(parent.clone()),
                    beside_default: None,
                    moves_at_most: None,
                }),
                Change::Table(TableChange::CreateTable {
                    uid: Uid::derived(UidKind::Table, "app.n_1", 0),
                    name: p1.clone(),
                    table: Box::new(partition(column)),
                    beside_default: None,
                    moves_at_most: None,
                }),
                alter(&s, "app.f(integer)"),
            ]);
            assert_eq!(split_new_tables(&mut cs, &[&ids], pg().as_ref()), Ok(3));
            rebuilds(&mut cs, &BTreeSet::new());
            assert_eq!(
                after_their_parents_defaults(&mut cs, &declared, &[&ids], pg().as_ref()),
                Ok(usize::from(again)),
                "{column}"
            );
            let parents = cs.changes.iter().position(|p| {
                matches!(&p.change, Change::Column(ColumnChange::AlterColumnDefault { column, .. }) if column.table == n)
            });
            let own = cs.changes.iter().position(|p| {
                matches!(&p.change, Change::Partition(PartitionChange::SetPartitionDefault { table, column: c, to: Some(to), .. })
                    if *table == p1 && c.raw() == "v" && to == "7")
            });
            if again {
                assert_eq!(own, parents.map(|i| i + 1), "{:?}", cs.changes);
            } else {
                assert_eq!(own, None, "{:?}", cs.changes);
            }
        }

        // A row that omits `v` takes its default: the default stays for it.
        let insert = Change::Row(RowChange::InsertRow {
            table: n.clone(),
            key_column: "id".into(),
            identity_key: false,
            key: pbps_model::RowKey::from("1"),
            row: pbps_model::Row::default(),
            defaults: BTreeMap::from([("v".into(), "app.f(1)".to_owned())]),
            types: BTreeMap::new(),
        });
        let mut cs = plan(vec![create.clone(), insert, alter(&s, "app.f(integer)")]);
        assert_eq!(split_new_tables(&mut cs, &[&ids], pg().as_ref()), Ok(2));
        assert_eq!(
            table_of(&cs).columns["v"].value_source,
            pbps_model::ValueSource::Default("app.f(1)".into())
        );

        // No function rebuilt: the table is left as the differ wrote it.
        let mut cs = plan(vec![create]);
        assert_eq!(split_new_tables(&mut cs, &[&ids], pg().as_ref()), Ok(0));
        assert_eq!(table_of(&cs), t);
    }

    /// A function new to the database, with nothing rebuilt, is a boundary
    /// too: a check, a default and a generation expression calling it follow
    /// its `CREATE FUNCTION` (DEC-942.1). A column added with a generation
    /// expression that calls nothing the plan creates stays ahead of it, where
    /// the function may read the column (DEC-1364.1). A new procedure is no
    /// boundary: nothing calls one from an expression.
    #[test]
    fn what_may_call_a_new_function_follows_its_create() {
        let new_routine = |kind| {
            Change::Module(ModuleChange::CreateModule {
                id: id("app.h(integer)"),
                module: Box::new(module(
                    kind,
                    "(x integer) RETURNS integer LANGUAGE sql IMMUTABLE AS $$ SELECT x $$",
                )),
            })
        };
        let recompute = Change::Column(ColumnChange::AlterColumnExpression {
            uid: "c_d4e5f6".parse().unwrap(),
            column: TableName::new("app", "t").column("g"),
            from: "id * 2".into(),
            to: "app.h(id)".into(),
        });
        let mut generated = pbps_model::Column::new("integer".parse().unwrap());
        generated.value_source = pbps_model::ValueSource::Generated(pbps_model::Generated {
            expression: "id * 2".into(),
            stored: true,
        });
        let mut cs = plan(vec![
            check_of("ck", "app.h(id) >= 0"),
            default_of("t", "app.h(1)"),
            recompute.clone(),
            Change::Column(ColumnChange::AddColumn {
                uid: "c_a1b2c3".parse().unwrap(),
                table: TableName::new("app", "t"),
                name: "read".into(),
                column: Box::new(generated),
            }),
            new_routine(ModuleKind::Function),
        ]);
        assert_eq!(rebuilds(&mut cs, &BTreeSet::new()), 3);
        assert!(
            matches!(
                cs.changes[0].change,
                Change::Column(ColumnChange::AddColumn { .. })
            ) && matches!(
                cs.changes[1].change,
                Change::Module(ModuleChange::CreateModule { .. })
            ),
            "{:?}",
            names(&cs)
        );
        let mut cs = plan(vec![
            check_of("ck", "app.h(id) >= 0"),
            recompute,
            new_routine(ModuleKind::Procedure),
        ]);
        let before = names(&cs);
        assert_eq!(rebuilds(&mut cs, &BTreeSet::new()), 0);
        assert_eq!(names(&cs), before);
    }

    fn routine(name: &str, body: &str) -> Change {
        Change::Module(ModuleChange::CreateModule {
            id: id(name),
            module: Box::new(module(
                ModuleKind::Function,
                &format!("() RETURNS integer LANGUAGE sql IMMUTABLE AS $$ {body} $$"),
            )),
        })
    }

    fn new_view(name: &str, definition: &str) -> Change {
        Change::Module(ModuleChange::CreateModule {
            id: id(name),
            module: Box::new(module(ModuleKind::View, definition)),
        })
    }

    /// A column `app.t.<name>` added with a generation expression, or with
    /// a default when `generated` is false.
    fn add_column(name: &str, expression: &str, generated: bool) -> Change {
        let mut column = Column::new("integer".parse().unwrap());
        if generated {
            column.value_source = pbps_model::ValueSource::Generated(pbps_model::Generated {
                expression: expression.into(),
                stored: true,
            });
        } else {
            column.value_source = pbps_model::ValueSource::Default(expression.into());
        }
        Change::Column(ColumnChange::AddColumn {
            uid: Uid::derived(UidKind::Column, &format!("app.t.{name}"), 0),
            table: TableName::new("app", "t"),
            name: name.into(),
            column: Box::new(column),
        })
    }

    /// DEC-1364.1: an addition whose text names no function the plan creates
    /// or rebuilds keeps the differ's place, beside a rebuilt function; and a
    /// new table keeps such parts inside its `CREATE TABLE`.
    #[test]
    fn an_addition_naming_no_created_function_keeps_its_place() {
        let (s, _) = declared();
        let mut cs = plan(vec![
            check_of("ck", "id > 0"),
            default_of("t", "0"),
            add_index("ix_filtered", Some("id > 0")),
            Change::Column(ColumnChange::AlterColumnExpression {
                uid: "c_d4e5f6".parse().unwrap(),
                column: TableName::new("app", "t").column("g"),
                from: "id * 2".into(),
                to: "id * 3".into(),
            }),
            add_column("h", "id * 2", true),
            // A longer name is no call, in code or in a literal.
            check_of("ck_longer", "note <> 'app.ff(1)' AND app.ff(id) > 0"),
            alter(&s, "app.f(integer)"),
        ]);
        let before = names(&cs);
        assert_eq!(rebuilds(&mut cs, &BTreeSet::new()), 0);
        assert_eq!(names(&cs), before);

        let n = TableName::new("app", "n");
        let mut t = Table::default();
        t.columns.insert(
            "id".into(),
            Column::new("integer".parse().unwrap()).not_null(),
        );
        t.checks.insert(
            "ck_calls".into(),
            CheckConstraint {
                expression: "app.f(id) >= 0".into(),
            },
        );
        t.checks.insert(
            "ck_plain".into(),
            CheckConstraint {
                expression: "id > 0".into(),
            },
        );
        let mut cs = plan(vec![
            Change::Table(TableChange::CreateTable {
                uid: Uid::derived(UidKind::Table, "app.n", 0),
                name: n,
                table: Box::new(t),
                beside_default: None,
                moves_at_most: None,
            }),
            alter(&s, "app.f(integer)"),
        ]);
        assert_eq!(split_new_tables(&mut cs, &[], pg().as_ref()), Ok(1));
        #[allow(clippy::wildcard_enum_match_arm)]
        match &cs.changes[0].change {
            Change::Table(TableChange::CreateTable { table, .. }) => {
                assert_eq!(
                    table
                        .checks
                        .keys()
                        .map(pbps_model::ObjectLocalName::raw)
                        .collect::<Vec<_>>(),
                    ["ck_plain"]
                );
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(names(&cs)[1], "add check ck_calls");
    }

    #[test]
    fn ordinary_modules_checks_and_rows_without_a_handover_keep_their_bytes() {
        let ordinary = Change::Module(ModuleChange::AlterModule {
            id: ModuleId::Trigger {
                on: TableName::new("app", "t"),
                name: "audit".into(),
            },
            module: Box::new(module(
                ModuleKind::Trigger,
                "AFTER INSERT ON app.t FOR EACH ROW EXECUTE FUNCTION app.fire()",
            )),
        });
        for function in [false, true] {
            let mut cs = plan(vec![
                Change::Row(RowChange::InsertRow {
                    table: TableName::new("app", "t"),
                    key_column: "id".into(),
                    identity_key: false,
                    key: pbps_model::RowKey("1".into()),
                    row: pbps_model::Row::default(),
                    defaults: BTreeMap::new(),
                    types: BTreeMap::new(),
                }),
                check_of("positive", "id > 0"),
                ordinary.clone(),
                new_view("app.v", "SELECT id FROM app.t"),
            ]);
            if function {
                cs.changes
                    .push(PlannedChange::new(routine("app.f()", "SELECT 1")));
            }
            let bytes = serde_json::to_vec(&cs).unwrap();
            let sql = rendered(&cs);
            let schedule = Schedule::new(cs.changes.len());
            assert_eq!(
                super::test_adapters::after_the_rebuilds(
                    &mut cs,
                    &BTreeSet::new(),
                    &ModuleDeps::new(),
                    &Schema::default(),
                    schedule,
                    pg().as_ref(),
                ),
                Ok(0)
            );
            assert_eq!(serde_json::to_vec(&cs).unwrap(), bytes);
            assert_eq!(rendered(&cs), sql);
        }
    }

    /// The adapter compares the pass with its oracle, so an exclusion that
    /// calls a function the plan creates is moved behind it by both or the
    /// comparison fails; one that calls none, and a drop, move in neither.
    #[test]
    fn an_exclusion_calling_a_created_function_moves_behind_it_in_the_pass_and_its_oracle() {
        let exclusion = |key: pbps_model::IndexColumn, filter: Option<&str>, to: bool| {
            Change::Constraint(ConstraintChange::SetExclusion {
                table: TableName::new("app", "booking"),
                name: "xc".into(),
                from: None,
                to: to.then(|| {
                    Box::new(pbps_model::ExclusionConstraint {
                        method: pbps_model::IndexMethod::Gist,
                        keys: vec![pbps_model::ExclusionKey {
                            key,
                            operator: pbps_model::OperatorRef::symbol("&&").unwrap(),
                        }],
                        include: Vec::new(),
                        filter: filter.map(str::to_owned),
                        storage_parameters: Default::default(),
                        timing: pbps_model::ExclusionTiming::Immediate,
                    })
                }),
                rehearsal: None,
            })
        };
        let moved = |change: Change| {
            let mut cs = plan(vec![change, routine("app.f()", "SELECT 1")]);
            let schedule = Schedule::new(cs.changes.len());
            super::test_adapters::after_the_rebuilds(
                &mut cs,
                &BTreeSet::new(),
                &ModuleDeps::new(),
                &Schema::default(),
                schedule,
                pg().as_ref(),
            )
        };
        let call = pbps_model::IndexColumn {
            key: pbps_model::IndexKey::Expression("app.f(a)".into()),
            descending: false,
            opclass: None,
            collation: None,
            opclass_parameters: Default::default(),
        };
        assert_eq!(moved(exclusion(call.clone(), None, true)), Ok(1));
        assert_eq!(
            moved(exclusion(
                pbps_model::IndexColumn::column("a"),
                Some("app.f(a) > 0"),
                true
            )),
            Ok(1)
        );
        // Negative: nothing it reads is a created function.
        assert_eq!(
            moved(exclusion(pbps_model::IndexColumn::column("a"), None, true)),
            Ok(0)
        );
        // Negative: a drop calls nothing.
        assert_eq!(moved(exclusion(call, None, false)), Ok(0));
    }

    #[test]
    fn a_constraint_slot_cycle_is_refused_with_its_steps_named() {
        let mut cs = plan(vec![
            Change::Constraint(ConstraintChange::AddCheck {
                table: TableName::new("app", "p0"),
                name: "audit".into(),
                constraint: CheckConstraint {
                    expression: "id > 0".into(),
                },
            }),
            Change::Module(ModuleChange::AlterModule {
                id: ModuleId::Trigger {
                    on: TableName::new("app", "t"),
                    name: "audit".into(),
                },
                module: Box::new(module(
                    ModuleKind::Trigger,
                    "AFTER INSERT ON app.t FOR EACH ROW EXECUTE FUNCTION app.fire()",
                )),
            }),
        ]);
        let mut order = Schedule::new(cs.changes.len());
        order.edge(1, 0, Source::Effect, OrderReason::Identity);
        order.edge(0, 1, Source::Lexical, OrderReason::Structural);
        let original = cs.clone();
        let why = super::test_adapters::after_the_rebuilds(
            &mut cs,
            &BTreeSet::new(),
            &ModuleDeps::new(),
            &Schema::default(),
            order,
            pg().as_ref(),
        )
        .unwrap_err();
        assert_eq!(
            why,
            "these steps wait on one another: `app.p0`, `app.t.audit`; because `app.p0` before `app.t.audit` (structural, Lexical), `app.t.audit` before `app.p0` (identity, Effect)"
        );
        assert_eq!(cs, original);
    }

    #[test]
    fn a_delayed_partition_keeps_its_readers_after_it_and_refuses_a_row_cycle() {
        let parent = TableName::new("app", "t");
        let child = TableName::new("app", "p0");
        let shape = Table {
            columns: [("id".into(), Column::new("integer".parse().unwrap()))].into(),
            partition_of: Some(pbps_model::PartitionOf {
                parent: parent.clone(),
                bound: pbps_model::PartitionBound::Default,
                columns: Default::default(),
            }),
            ..Table::default()
        };
        let declaration = Schema {
            tables: [
                (parent.clone(), Table::default()),
                (child.clone(), shape.clone()),
            ]
            .into(),
            ..Schema::default()
        };
        for row in [None, Some(child.clone()), Some(parent.clone())] {
            let mut cs = plan(vec![
                Change::Table(TableChange::CreateTable {
                    uid: Uid::derived(UidKind::Table, "child", 0),
                    name: child.clone(),
                    table: Box::new(shape.clone()),
                    beside_default: None,
                    moves_at_most: None,
                }),
                if let Some(table) = &row {
                    Change::Row(RowChange::InsertRow {
                        table: table.clone(),
                        key_column: "id".into(),
                        identity_key: false,
                        key: pbps_model::RowKey("1".into()),
                        row: pbps_model::Row::default(),
                        defaults: BTreeMap::new(),
                        types: BTreeMap::new(),
                    })
                } else {
                    Change::Constraint(ConstraintChange::AddCheck {
                        table: child.clone(),
                        name: "positive".into(),
                        constraint: CheckConstraint {
                            expression: "id > 0".into(),
                        },
                    })
                },
                Change::Module(ModuleChange::AlterModule {
                    id: ModuleId::Trigger {
                        on: parent.clone(),
                        name: "audit".into(),
                    },
                    module: Box::new(module(
                        ModuleKind::Trigger,
                        "AFTER INSERT ON app.t FOR EACH ROW EXECUTE FUNCTION app.f()",
                    )),
                }),
            ]);
            let original = cs.clone();
            let mut order = Schedule::new(cs.changes.len());
            order.edge(2, 0, Source::Effect, OrderReason::Identity);
            let result = super::test_adapters::after_the_rebuilds(
                &mut cs,
                &BTreeSet::new(),
                &ModuleDeps::new(),
                &declaration,
                order,
                pg().as_ref(),
            );
            if row.is_some() {
                let why = result.unwrap_err();
                assert!(
                    why.contains("these steps wait on one another")
                        && why.contains("app.p0")
                        && why.contains("app.t.audit"),
                    "{why}"
                );
                assert_eq!(cs, original);
            } else {
                assert!(result.is_ok(), "{result:?}");
                assert!(matches!(
                    cs.changes[0].change,
                    Change::Module(ModuleChange::AlterModule { .. })
                ));
                assert!(matches!(
                    cs.changes[1].change,
                    Change::Table(TableChange::CreateTable { .. })
                ));
                assert!(matches!(
                    cs.changes[2].change,
                    Change::Constraint(ConstraintChange::AddCheck { .. })
                ));
            }
        }
    }

    /// DEC-1364.1: a column added with an expression calling a new function
    /// follows that function's create, and a module that reads the column
    /// follows the column, though the differ put it ahead of the function. A
    /// column calling nothing new, and a module reading it, keep their
    /// places.
    #[test]
    fn a_column_calling_a_new_function_follows_it_and_its_readers_follow_the_column() {
        for generated in [true, false] {
            let mut cs = plan(vec![
                add_column("g", "app.f(1)", generated),
                add_column("plain", "id * 2", true),
                routine("app.a_reader()", "SELECT g FROM app.t LIMIT 1"),
                routine("app.f(integer)", "SELECT 1"),
                routine("app.z()", "SELECT plain FROM app.t LIMIT 1"),
            ]);
            assert_eq!(rebuilds(&mut cs, &BTreeSet::new()), 1);
            let at =
                |f: &dyn Fn(&Change) -> bool| cs.changes.iter().position(|p| f(&p.change)).unwrap();
            let column = |name: &str| {
                at(
                    &|c| matches!(c, Change::Column(ColumnChange::AddColumn { name: n, .. }) if n.raw() == name),
                )
            };
            let created = |name: &str| {
                at(
                    &|c| matches!(c, Change::Module(ModuleChange::CreateModule { id: i, .. }) if *i == id(name)),
                )
            };
            let order = names(&cs);
            assert!(created("app.f(integer)") < column("g"), "{order:?}");
            assert!(column("g") < created("app.a_reader()"), "{order:?}");
            assert_eq!(column("plain"), 0, "{order:?}");
            assert!(created("app.f(integer)") < created("app.z()"), "{order:?}");
        }
    }

    /// Without a known SET EXPRESSION capability, a generation reading a
    /// later column keeps the whole-table hold (DEC-1503.1). A reader waits
    /// too; a table generating from nothing new remains before the function.
    #[test]
    fn a_generation_reading_a_later_column_keeps_the_whole_table_hold_offline() {
        let table = |name: &str, expression: &str| {
            let mut t = Table::default();
            t.columns.insert(
                "id".into(),
                Column::new("integer".parse().unwrap()).not_null(),
            );
            let mut g = Column::new("integer".parse().unwrap());
            g.value_source = pbps_model::ValueSource::Generated(pbps_model::Generated {
                expression: expression.into(),
                stored: true,
            });
            t.columns.insert("g".into(), g);
            t.columns
                .insert("later".into(), Column::new("integer".parse().unwrap()));
            Change::Table(TableChange::CreateTable {
                uid: Uid::derived(UidKind::Table, name, 0),
                name: name.parse().unwrap(),
                table: Box::new(t),
                beside_default: None,
                moves_at_most: None,
            })
        };
        let mut cs = plan(vec![
            table("app.n", "app.f(later)"),
            table("app.plain", "id * 2"),
            routine("app.a_reader()", "SELECT g FROM app.n LIMIT 1"),
            routine("app.f(integer)", "SELECT 1"),
        ]);
        assert_eq!(split_new_tables(&mut cs, &[], pg().as_ref()), Ok(0));
        assert_eq!(rebuilds(&mut cs, &BTreeSet::new()), 1);
        let at =
            |f: &dyn Fn(&Change) -> bool| cs.changes.iter().position(|p| f(&p.change)).unwrap();
        let created = |name: &str| {
            at(
                &|c| matches!(c, Change::Module(ModuleChange::CreateModule { id: i, .. }) if *i == id(name)),
            )
        };
        let table_at = |name: &str| {
            at(
                &|c| matches!(c, Change::Table(TableChange::CreateTable { name: n, .. }) if n.raw().to_string() == name),
            )
        };
        let order = names(&cs);
        assert!(
            table_at("app.plain") < created("app.f(integer)"),
            "{order:?}"
        );
        assert!(created("app.f(integer)") < table_at("app.n"), "{order:?}");
        assert!(table_at("app.n") < created("app.a_reader()"), "{order:?}");
        #[allow(clippy::wildcard_enum_match_arm)]
        match &cs.changes[table_at("app.n")].change {
            Change::Table(TableChange::CreateTable { table, .. }) => {
                assert_eq!(
                    table
                        .columns
                        .keys()
                        .map(pbps_model::ColumnName::raw)
                        .collect::<Vec<_>>(),
                    ["id", "g", "later"]
                );
            }
            other => panic!("{other:?}"),
        }
    }

    /// A new partition's own default calling a new function holds the whole
    /// partition after that function (#1578, DEC-1364.1): unlike a table's
    /// generated suffix, the partition has no column of its own to split
    /// the default into. A partition whose own default calls nothing new, and
    /// its parent, keep their places.
    #[test]
    fn a_new_partitions_own_default_calling_a_new_function_follows_it_whole() {
        let partition = |name: &str, default: &str| {
            let t = Table {
                partition_of: Some(pbps_model::PartitionOf {
                    parent: "app.ev".parse().unwrap(),
                    bound: pbps_model::PartitionBound::Default,
                    columns: [(
                        "v".into(),
                        pbps_model::PartitionColumn {
                            default: Some(default.to_owned()),
                            not_null: false,
                        },
                    )]
                    .into(),
                }),
                ..Table::default()
            };
            Change::Table(TableChange::CreateTable {
                uid: Uid::derived(UidKind::Table, name, 0),
                name: name.parse().unwrap(),
                table: Box::new(t),
                beside_default: None,
                moves_at_most: None,
            })
        };
        let mut parent = Table::default();
        parent
            .columns
            .insert("v".into(), Column::new("integer".parse().unwrap()));
        parent.partition_by = Some(pbps_model::PartitionBy {
            external: false,
            columns: vec!["v".into()],
            strategy: Default::default(),
        });
        let mut cs = plan(vec![
            Change::Table(TableChange::CreateTable {
                uid: Uid::derived(UidKind::Table, "app.ev", 0),
                name: "app.ev".parse().unwrap(),
                table: Box::new(parent),
                beside_default: None,
                moves_at_most: None,
            }),
            partition("app.ev_new", "app.f(1)"),
            partition("app.ev_plain", "7"),
            routine("app.f(integer)", "SELECT 1"),
        ]);
        assert_eq!(rebuilds(&mut cs, &BTreeSet::new()), 1);
        let at =
            |f: &dyn Fn(&Change) -> bool| cs.changes.iter().position(|p| f(&p.change)).unwrap();
        let table_at = |name: &str| {
            at(
                &|c| matches!(c, Change::Table(TableChange::CreateTable { name: n, .. }) if n.raw().to_string() == name),
            )
        };
        let function = at(
            &|c| matches!(c, Change::Module(ModuleChange::CreateModule { id: i, .. }) if *i == id("app.f(integer)")),
        );
        let order = names(&cs);
        assert!(function < table_at("app.ev_new"), "{order:?}");
        assert!(table_at("app.ev") < function, "{order:?}");
        assert!(table_at("app.ev_plain") < function, "{order:?}");
    }

    /// A partition made beside a DEFAULT, whose own default calls a function
    /// the plan creates later, is not held behind it: its default is set by
    /// a `SetPartitionDefault` after the function, and the create keeps its
    /// place before what must follow the move — the DEFAULT's tightenings, a
    /// key into the tree, a trigger on the DEFAULT, a row write (#1763
    /// review). A plain partition's create is still held, as #1578 holds it.
    #[test]
    fn a_move_out_of_a_default_is_not_held_and_its_own_default_follows_the_function() {
        let partition = |default: Option<&str>| Table {
            partition_of: Some(pbps_model::PartitionOf {
                parent: "app.ev".parse().unwrap(),
                bound: pbps_model::PartitionBound::Range {
                    from: vec![pbps_model::BoundDatum::Value("1".into())],
                    to: vec![pbps_model::BoundDatum::Value("2".into())],
                },
                columns: [
                    (
                        "v".into(),
                        pbps_model::PartitionColumn {
                            default: Some("app.f(1)".to_owned()),
                            not_null: false,
                        },
                    ),
                    (
                        "w".into(),
                        pbps_model::PartitionColumn {
                            default: default.map(str::to_owned),
                            not_null: true,
                        },
                    ),
                ]
                .into(),
            }),
            ..Table::default()
        };
        let fk_into = |table: &str| {
            Box::new(pbps_model::ForeignKey {
                columns: vec!["v".into()],
                references_table: table.parse().unwrap(),
                references_columns: vec!["v".into()],
                on_delete: pbps_model::ReferentialAction::default(),
                on_update: pbps_model::ReferentialAction::default(),
            })
        };
        let trigger = Change::Module(ModuleChange::CreateModule {
            id: ModuleId::Trigger {
                on: pbps_model::ObjectName::new("app", "ev_rest"),
                name: "audit".into(),
            },
            module: Box::new(module(
                ModuleKind::Trigger,
                "AFTER DELETE ON app.ev_rest FOR EACH STATEMENT EXECUTE FUNCTION app.note()",
            )),
        });
        let mut cs = plan(vec![
            Change::Table(TableChange::CreateTable {
                uid: Uid::derived(UidKind::Table, "app.ev_1", 0),
                name: "app.ev_1".parse().unwrap(),
                table: Box::new(partition(Some("7"))),
                beside_default: Some("app.ev_rest".parse().unwrap()),
                moves_at_most: None,
            }),
            Change::Table(TableChange::CreateTable {
                uid: Uid::derived(UidKind::Table, "app.ev_plain", 0),
                name: "app.ev_plain".parse().unwrap(),
                table: Box::new(partition(None)),
                beside_default: None,
                moves_at_most: None,
            }),
            Change::Partition(PartitionChange::SetPartitionNotNull {
                uid: Uid::derived(UidKind::Column, "app.ev_rest", 0),
                table: "app.ev_rest".parse().unwrap(),
                column: "v".into(),
                not_null: true,
            }),
            Change::Constraint(ConstraintChange::AddForeignKey {
                table: "app.child".parse().unwrap(),
                name: "child_ev_fk".into(),
                constraint: fk_into("app.ev"),
            }),
            trigger,
            routine("app.f(integer)", "SELECT 1"),
        ]);
        assert_eq!(rebuilds(&mut cs, &BTreeSet::new()), 1);
        let order = names(&cs);
        let at =
            |f: &dyn Fn(&Change) -> bool| cs.changes.iter().position(|p| f(&p.change)).unwrap();
        let function = at(
            &|c| matches!(c, Change::Module(ModuleChange::CreateModule { id: i, .. }) if *i == id("app.f(integer)")),
        );
        let create = |n: &str| {
            at(
                &|c| matches!(c, Change::Table(TableChange::CreateTable { name, .. }) if name.raw().to_string() == n),
            )
        };
        let set = at(&|c| {
            matches!(
                c,
                Change::Partition(PartitionChange::SetPartitionDefault { .. })
            )
        });
        assert_eq!(create("app.ev_1"), 0, "{order:?}");
        assert!(function < set, "{order:?}");
        let Change::Partition(PartitionChange::SetPartitionDefault {
            table,
            column,
            from,
            to,
            ..
        }) = &cs.changes[set].change
        else {
            unreachable!()
        };
        assert_eq!(
            (table.raw().to_string(), column.raw(), from, to.as_deref()),
            ("app.ev_1".to_owned(), "v", &None, Some("app.f(1)")),
        );
        // The create no longer carries the default it hands over; a default
        // calling nothing new, and a NOT NULL, stay in it.
        let Change::Table(TableChange::CreateTable { table, .. }) = &cs.changes[0].change else {
            unreachable!()
        };
        let own = &table.partition_of.as_ref().unwrap().columns;
        assert!(!own.contains_key("v"), "{own:?}");
        assert_eq!(own["w"].default.as_deref(), Some("7"));
        assert!(own["w"].not_null);
        // What must follow the move keeps its place after it.
        let trigger = at(
            &|c| matches!(c, Change::Module(ModuleChange::CreateModule { module, .. }) if module.kind == ModuleKind::Trigger),
        );
        let key = at(&|c| {
            matches!(
                c,
                Change::Constraint(ConstraintChange::AddForeignKey { .. })
            )
        });
        let tightened = at(&|c| {
            matches!(
                c,
                Change::Partition(PartitionChange::SetPartitionNotNull { .. })
            )
        });
        assert!(create("app.ev_1") < tightened, "{order:?}");
        assert!(
            tightened < key && key < trigger && trigger < function,
            "{order:?}"
        );
        // Negative: a partition with no DEFAULT beside it moves nothing, and
        // is held behind the function as before, its default in place.
        assert!(function < create("app.ev_plain"), "{order:?}");
        assert_eq!(
            cs.changes
                .iter()
                .filter(|p| matches!(
                    p.change,
                    Change::Partition(PartitionChange::SetPartitionDefault { .. })
                ))
                .count(),
            1,
            "{order:?}"
        );
    }

    /// A partition made beside a DEFAULT, with its own default and NOT NULL on
    /// a column the parent adds behind a function the column's default calls,
    /// is not held with that column: both are split off and follow it, and
    /// the DEFAULT's tightening keeps its place after the move (#1763
    /// review). With an own index on that column instead, which cannot be
    /// split off, the plan is refused by name.
    #[test]
    fn a_move_beside_a_column_added_behind_a_function_is_not_held_with_it() {
        let make = |indexed: bool| {
            let mut t = Table {
                partition_of: Some(pbps_model::PartitionOf {
                    parent: "app.ev".parse().unwrap(),
                    bound: pbps_model::PartitionBound::Range {
                        from: vec![pbps_model::BoundDatum::Value("1".into())],
                        to: vec![pbps_model::BoundDatum::Value("2".into())],
                    },
                    columns: [(
                        "extra".into(),
                        pbps_model::PartitionColumn {
                            default: Some("9".to_owned()),
                            not_null: true,
                        },
                    )]
                    .into(),
                }),
                ..Table::default()
            };
            if indexed {
                t.indexes.insert(
                    "ev_1_extra".into(),
                    pbps_model::Index {
                        columns: vec![pbps_model::IndexColumn {
                            key: pbps_model::IndexKey::Column("extra".into()),
                            descending: false,
                            opclass: None,
                            collation: None,
                            opclass_parameters: Default::default(),
                        }],
                        include: Vec::new(),
                        unique: false,
                        filter: None,
                        method: Default::default(),
                        storage_parameters: Default::default(),
                        filegroup: None,
                    },
                );
            }
            let mut extra = Column::new("integer".parse().unwrap());
            extra.value_source = pbps_model::ValueSource::Default("app.f(1)".into());
            plan(vec![
                Change::Column(ColumnChange::AddColumn {
                    uid: Uid::derived(UidKind::Column, "app.ev.extra", 0),
                    table: "app.ev".parse().unwrap(),
                    name: "extra".into(),
                    column: Box::new(extra),
                }),
                Change::Table(TableChange::CreateTable {
                    uid: Uid::derived(UidKind::Table, "app.ev_1", 0),
                    name: "app.ev_1".parse().unwrap(),
                    table: Box::new(t),
                    beside_default: Some("app.ev_rest".parse().unwrap()),
                    moves_at_most: None,
                }),
                Change::Partition(PartitionChange::SetPartitionNotNull {
                    uid: Uid::derived(UidKind::Table, "app.ev_rest", 0),
                    table: "app.ev_rest".parse().unwrap(),
                    column: "v".into(),
                    not_null: true,
                }),
                routine("app.f(integer)", "SELECT 1"),
            ])
        };
        let mut cs = make(false);
        rebuilds(&mut cs, &BTreeSet::new());
        let order = names(&cs);
        let at =
            |f: &dyn Fn(&Change) -> bool| cs.changes.iter().position(|p| f(&p.change)).unwrap();
        let function = at(
            &|c| matches!(c, Change::Module(ModuleChange::CreateModule { id: i, .. }) if *i == id("app.f(integer)")),
        );
        let added = at(&|c| matches!(c, Change::Column(ColumnChange::AddColumn { .. })));
        let create = at(&|c| matches!(c, Change::Table(TableChange::CreateTable { .. })));
        let tightened = at(
            &|c| matches!(c, Change::Partition(PartitionChange::SetPartitionNotNull { table, .. }) if table.name == "ev_rest"),
        );
        let own_default = at(&|c| {
            matches!(c, Change::Partition(PartitionChange::SetPartitionDefault { table, column, to, .. })
            if table.name == "ev_1" && column.raw() == "extra" && to.as_deref() == Some("9"))
        });
        let own_not_null = at(&|c| {
            matches!(c, Change::Partition(PartitionChange::SetPartitionNotNull { table, column, not_null: true, .. })
            if table.name == "ev_1" && column.raw() == "extra")
        });
        assert!(create < tightened && tightened < function, "{order:?}");
        assert!(function < added, "{order:?}");
        assert!(added < own_default && added < own_not_null, "{order:?}");
        let Change::Table(TableChange::CreateTable { table, .. }) = &cs.changes[create].change
        else {
            unreachable!()
        };
        assert!(
            table.partition_of.as_ref().unwrap().columns.is_empty(),
            "{order:?}"
        );
        // Negative: an own index on the column cannot be split off, and the
        // plan is refused by name rather than letting the tightening past.
        let mut indexed = make(true);
        split_moving_defaults(&mut indexed, &pbps_model::Schema::default(), pg().as_ref());
        let why = after_the_rebuilds(
            &mut indexed,
            &BTreeSet::new(),
            &ModuleDeps::new(),
            &pbps_model::Schema::default(),
            pg().as_ref(),
        )
        .unwrap_err();
        assert!(
            why.contains("app.ev_1 is made beside the DEFAULT partition app.ev_rest")
                && why.contains("Add the column in one plan and the partition in the next"),
            "{why}"
        );
    }

    /// A new partitioned parent held behind the function its generated column
    /// calls takes its new partitions with it, since `CREATE … PARTITION OF`
    /// needs the parent standing (#1586): the order is function, parent,
    /// partition. A partition of a parent that is not held keeps its place.
    #[test]
    fn a_held_new_parent_takes_its_new_partitions_with_it() {
        let parent = |name: &str, generated: Option<&str>| {
            let mut t = Table::default();
            t.columns
                .insert("k".into(), Column::new("integer".parse().unwrap()));
            if let Some(expression) = generated {
                let mut g = Column::new("integer".parse().unwrap());
                g.value_source = pbps_model::ValueSource::Generated(pbps_model::Generated {
                    expression: expression.into(),
                    stored: true,
                });
                t.columns.insert("g".into(), g);
            }
            t.partition_by = Some(pbps_model::PartitionBy {
                external: false,
                columns: vec!["k".into()],
                strategy: Default::default(),
            });
            Change::Table(TableChange::CreateTable {
                uid: Uid::derived(UidKind::Table, name, 0),
                name: name.parse().unwrap(),
                table: Box::new(t),
                beside_default: None,
                moves_at_most: None,
            })
        };
        let partition = |name: &str, of: &str| {
            Change::Table(TableChange::CreateTable {
                uid: Uid::derived(UidKind::Table, name, 0),
                name: name.parse().unwrap(),
                table: Box::new(Table {
                    partition_of: Some(pbps_model::PartitionOf {
                        parent: of.parse().unwrap(),
                        bound: pbps_model::PartitionBound::Default,
                        columns: Default::default(),
                    }),
                    ..Table::default()
                }),
                beside_default: None,
                moves_at_most: None,
            })
        };
        let mut cs = plan(vec![
            parent("app.ev", Some("app.f(k)")),
            partition("app.ev_1", "app.ev"),
            parent("app.other", None),
            partition("app.other_1", "app.other"),
            routine("app.f(integer)", "SELECT 1"),
        ]);
        rebuilds(&mut cs, &BTreeSet::new());
        let at =
            |f: &dyn Fn(&Change) -> bool| cs.changes.iter().position(|p| f(&p.change)).unwrap();
        let table_at = |name: &str| {
            at(
                &|c| matches!(c, Change::Table(TableChange::CreateTable { name: n, .. }) if n.raw().to_string() == name),
            )
        };
        let function = at(
            &|c| matches!(c, Change::Module(ModuleChange::CreateModule { id: i, .. }) if *i == id("app.f(integer)")),
        );
        let order = names(&cs);
        assert!(function < table_at("app.ev"), "{order:?}");
        assert!(table_at("app.ev") < table_at("app.ev_1"), "{order:?}");
        // Negative: the other tree calls nothing and stays ahead.
        assert!(table_at("app.other_1") < function, "{order:?}");
        assert!(table_at("app.other") < table_at("app.other_1"), "{order:?}");
    }

    /// A column a standing parent adds, held behind the function its default
    /// calls, takes with it a new partition that sets its own default on that
    /// column (#1692 review): the partition's `ALTER COLUMN` needs the column.
    /// A new partition with its own entries on other columns only is free.
    #[test]
    fn a_held_parent_column_takes_the_new_partitions_that_set_their_own_on_it() {
        let partition = |name: &str, column: &str| {
            Change::Table(TableChange::CreateTable {
                uid: Uid::derived(UidKind::Table, name, 0),
                name: name.parse().unwrap(),
                table: Box::new(Table {
                    partition_of: Some(pbps_model::PartitionOf {
                        parent: "app.ev".parse().unwrap(),
                        bound: pbps_model::PartitionBound::Default,
                        columns: [(
                            column.into(),
                            pbps_model::PartitionColumn {
                                default: Some("5".to_owned()),
                                not_null: false,
                            },
                        )]
                        .into(),
                    }),
                    ..Table::default()
                }),
                beside_default: None,
                moves_at_most: None,
            })
        };
        let index_on = |column: &str| pbps_model::Index {
            columns: vec![pbps_model::IndexColumn {
                key: pbps_model::IndexKey::Column(column.into()),
                descending: false,
                opclass: None,
                collation: None,
                opclass_parameters: Default::default(),
            }],
            include: Vec::new(),
            unique: false,
            filter: None,
            method: Default::default(),
            storage_parameters: Default::default(),
            filegroup: None,
        };
        // A new partition whose own index is on the column, with no own
        // default or NOT NULL on it, needs the column all the same.
        let indexed = |name: &str, index: &str, column: &str| {
            let Change::Table(TableChange::CreateTable {
                uid,
                name,
                mut table,
                ..
            }) = partition(name, "v")
            else {
                unreachable!("a partition is created");
            };
            table.indexes.insert(index.into(), index_on(column));
            Change::Table(TableChange::CreateTable {
                uid,
                name,
                table,
                beside_default: None,
                moves_at_most: None,
            })
        };
        // A standing partition's own changes on the column, and a default
        // on another parent's column of the same name.
        let standing_default = |table: &str, parent: &str| {
            Change::Partition(PartitionChange::SetPartitionDefault {
                uid: Uid::derived(UidKind::Table, table, 0),
                table: table.parse().unwrap(),
                parent: parent.parse().unwrap(),
                column: "extra".into(),
                from: None,
                to: Some("6".into()),
                fallback: None,
            })
        };
        let mut extra = Column::new("integer".parse().unwrap());
        extra.value_source = pbps_model::ValueSource::Default("app.f()".into());
        let mut cs = plan(vec![
            Change::Column(ColumnChange::AddColumn {
                uid: "c_a1b2c3".parse().unwrap(),
                table: TableName::new("app", "ev"),
                name: "extra".into(),
                column: Box::new(extra),
            }),
            partition("app.ev_new", "extra"),
            partition("app.ev_plain", "v"),
            indexed("app.ev_ix", "ev_ix_extra", "extra"),
            indexed("app.ev_ix_v", "ev_ix_v", "v"),
            standing_default("app.ev_1", "app.ev"),
            standing_default("app.x_1", "app.x"),
            // Each on a partition of its own, so that none follows another
            // change of its table rather than the column.
            Change::Partition(PartitionChange::SetPartitionNotNull {
                uid: Uid::derived(UidKind::Table, "app.ev_2", 0),
                table: "app.ev_2".parse().unwrap(),
                column: "extra".into(),
                not_null: true,
            }),
            Change::Index(IndexChange::AddIndex {
                table: "app.ev_3".parse().unwrap(),
                name: "ev_3_extra".into(),
                index: Box::new(index_on("extra")),
                clustered: false,
                rehearsal: None,
            }),
            // A table that is no partition of `app.ev`, with an index on a
            // column of the same name: free to go ahead (#1692 review).
            Change::Index(IndexChange::AddIndex {
                table: "app.u".parse().unwrap(),
                name: "u_extra".into(),
                index: Box::new(index_on("extra")),
                clustered: false,
                rehearsal: None,
            }),
            routine("app.f()", "SELECT 1"),
        ]);
        let mut declared = pbps_model::Schema::default();
        for (table, parent) in [
            ("app.ev_2", "app.ev"),
            ("app.ev_3", "app.ev"),
            ("app.x_1", "app.x"),
        ] {
            declared.tables.insert(
                table.parse().unwrap(),
                Table {
                    partition_of: Some(pbps_model::PartitionOf {
                        parent: parent.parse().unwrap(),
                        bound: pbps_model::PartitionBound::Default,
                        columns: Default::default(),
                    }),
                    ..Table::default()
                },
            );
        }
        after_the_rebuilds(
            &mut cs,
            &BTreeSet::new(),
            &ModuleDeps::new(),
            &declared,
            pg().as_ref(),
        )
        .unwrap();
        let at =
            |f: &dyn Fn(&Change) -> bool| cs.changes.iter().position(|p| f(&p.change)).unwrap();
        let table_at = |name: &str| {
            at(
                &|c| matches!(c, Change::Table(TableChange::CreateTable { name: n, .. }) if n.raw().to_string() == name),
            )
        };
        let function = at(
            &|c| matches!(c, Change::Module(ModuleChange::CreateModule { id: i, .. }) if *i == id("app.f()")),
        );
        let added = at(&|c| matches!(c, Change::Column(ColumnChange::AddColumn { .. })));
        let order = names(&cs);
        assert!(function < added, "{order:?}");
        assert!(added < table_at("app.ev_new"), "{order:?}");
        assert!(added < table_at("app.ev_ix"), "{order:?}");
        let default_at = |table: &str| {
            at(
                &|c| matches!(c, Change::Partition(PartitionChange::SetPartitionDefault { table: t, .. }) if t.raw().to_string() == table),
            )
        };
        assert!(added < default_at("app.ev_1"), "{order:?}");
        assert!(
            added
                < at(&|c| matches!(
                    c,
                    Change::Partition(PartitionChange::SetPartitionNotNull { .. })
                )),
            "{order:?}"
        );
        let index_at = |table: &str| {
            at(
                &|c| matches!(c, Change::Index(IndexChange::AddIndex { table: t, .. }) if t.raw().to_string() == table),
            )
        };
        assert!(added < index_at("app.ev_3"), "{order:?}");
        // Negative: an index of a table that is no partition of the parent.
        assert!(index_at("app.u") < function, "{order:?}");
        // Negative: another parent's partition default on its own `extra`.
        assert!(default_at("app.x_1") < function, "{order:?}");
        // Negative: a partition with nothing of its own on `extra` stays ahead.
        assert!(table_at("app.ev_plain") < function, "{order:?}");
        assert!(table_at("app.ev_ix_v") < function, "{order:?}");
    }

    /// An unsplittable table with a generation reading a later column
    /// keeps the offline hold without dragging an unrelated table behind it:
    /// when the function it calls reads that other table, the order other
    /// table, function, generated table exists
    /// and is found. A new table that names the held one still follows it.
    #[test]
    fn a_held_new_table_leaves_unrelated_new_tables_free() {
        let new_table = |name: &str, columns: &[(&str, Option<&str>)], key: Option<&str>| {
            let mut t = Table::default();
            for (column, expression) in columns {
                let mut c = Column::new("integer".parse().unwrap());
                c.value_source = expression.map_or(pbps_model::ValueSource::None, |expression| {
                    pbps_model::ValueSource::Generated(pbps_model::Generated {
                        expression: expression.into(),
                        stored: true,
                    })
                });
                t.columns.insert((*column).into(), c);
            }
            if let Some(target) = key {
                t.foreign_keys.insert(
                    "fk".into(),
                    pbps_model::ForeignKey {
                        columns: vec!["id".into()],
                        references_table: target.parse().unwrap(),
                        references_columns: vec!["id".into()],
                        on_delete: Default::default(),
                        on_update: Default::default(),
                    },
                );
            }
            Change::Table(TableChange::CreateTable {
                uid: Uid::derived(UidKind::Table, name, 0),
                name: name.parse().unwrap(),
                table: Box::new(t),
                beside_default: None,
                moves_at_most: None,
            })
        };
        // A later new table naming app.n only inside an OID-alias literal.
        let literal_table = || {
            let mut t = Table::default();
            let mut r = Column::new("regclass".parse().unwrap());
            r.value_source = pbps_model::ValueSource::Default("'app.n'::regclass".into());
            t.columns.insert("r".into(), r);
            Change::Table(TableChange::CreateTable {
                uid: Uid::derived(UidKind::Table, "app.literal", 0),
                name: "app.literal".parse().unwrap(),
                table: Box::new(t),
                beside_default: None,
                moves_at_most: None,
            })
        };
        // And a new partition naming it only in its own default (#1578).
        let literal_partition = || {
            Change::Table(TableChange::CreateTable {
                uid: Uid::derived(UidKind::Table, "app.part", 0),
                name: "app.part".parse().unwrap(),
                table: Box::new(Table {
                    partition_of: Some(pbps_model::PartitionOf {
                        parent: "app.other".parse().unwrap(),
                        bound: pbps_model::PartitionBound::Default,
                        columns: [(
                            "id".into(),
                            pbps_model::PartitionColumn {
                                default: Some("'app.n'::regclass::oid::integer".into()),
                                not_null: false,
                            },
                        )]
                        .into(),
                    }),
                    ..Table::default()
                }),
                beside_default: None,
                moves_at_most: None,
            })
        };
        let mut cs = plan(vec![
            new_table(
                "app.n",
                &[("id", None), ("g", Some("app.f(later)")), ("later", None)],
                None,
            ),
            new_table("app.other", &[("id", None)], None),
            new_table("app.child", &[("id", None)], Some("app.n")),
            literal_table(),
            literal_partition(),
            routine("app.f(integer)", "SELECT count(*)::integer FROM app.other"),
        ]);
        assert_eq!(split_new_tables(&mut cs, &[], pg().as_ref()), Ok(0));
        assert_eq!(rebuilds(&mut cs, &BTreeSet::new()), 1);
        let at =
            |f: &dyn Fn(&Change) -> bool| cs.changes.iter().position(|p| f(&p.change)).unwrap();
        let table_at = |name: &str| {
            at(
                &|c| matches!(c, Change::Table(TableChange::CreateTable { name: n, .. }) if n.raw().to_string() == name),
            )
        };
        let created = at(&|c| matches!(c, Change::Module(ModuleChange::CreateModule { .. })));
        let order = names(&cs);
        assert!(table_at("app.other") < created, "{order:?}");
        assert!(created < table_at("app.n"), "{order:?}");
        assert!(table_at("app.n") < table_at("app.child"), "{order:?}");
        assert!(table_at("app.n") < table_at("app.literal"), "{order:?}");
        assert!(table_at("app.n") < table_at("app.part"), "{order:?}");

        // Two tables held behind different functions keep their own order:
        // app.b waits for the earlier function but names app.a, which waits
        // for the later one.
        let mut cs = plan(vec![
            new_table(
                "app.a",
                &[("id", None), ("g", Some("app.f2(later)")), ("later", None)],
                None,
            ),
            new_table(
                "app.b",
                &[
                    ("id", None),
                    ("g", Some("app.f1(later)")),
                    ("r", Some("'app.a'::regclass::oid::integer")),
                    ("later", None),
                ],
                None,
            ),
            routine("app.f1(integer)", "SELECT 1"),
            routine("app.f2(integer)", "SELECT 2"),
        ]);
        assert_eq!(split_new_tables(&mut cs, &[], pg().as_ref()), Ok(0));
        assert_eq!(rebuilds(&mut cs, &BTreeSet::new()), 2);
        let order = names(&cs);
        let position = |name: &str| {
            cs.changes
                .iter()
                .position(|p| {
                    matches!(&p.change, Change::Table(TableChange::CreateTable { name: n, .. }) if n.raw().to_string() == name)
                        || matches!(&p.change, Change::Module(ModuleChange::CreateModule { id, .. }) if id.raw().to_string() == name)
                })
                .unwrap_or_else(|| panic!("{name} missing from {order:?}"))
        };
        assert!(position("app.f2(integer)") < position("app.a"), "{order:?}");
        assert!(position("app.a") < position("app.b"), "{order:?}");

        // An underscored name is not read as app.a's array type: its spelling
        // depends on what the target already holds (#1503), and guessing it
        // would close a cycle no order has. app.other names a declared
        // app.__a and is read by the function app.a calls.
        let mut other = Table::default();
        let mut r = Column::new("integer".parse().unwrap());
        r.value_source =
            pbps_model::ValueSource::Default("'app.__a'::regtype::oid::integer".into());
        other.columns.insert("r".into(), r);
        let mut cs = plan(vec![
            new_table(
                "app.a",
                &[("id", None), ("g", Some("app.f(later)")), ("later", None)],
                None,
            ),
            Change::Table(TableChange::CreateTable {
                uid: Uid::derived(UidKind::Table, "app.other", 0),
                name: "app.other".parse().unwrap(),
                table: Box::new(other),
                beside_default: None,
                moves_at_most: None,
            }),
            routine("app.f(integer)", "SELECT count(*)::integer FROM app.other"),
        ]);
        assert_eq!(split_new_tables(&mut cs, &[], pg().as_ref()), Ok(0));
        assert_eq!(rebuilds(&mut cs, &BTreeSet::new()), 1);
        let order = names(&cs);
        let position = |name: &str| {
            cs.changes
                .iter()
                .position(|p| {
                    matches!(&p.change, Change::Table(TableChange::CreateTable { name: n, .. }) if n.raw().to_string() == name)
                        || matches!(&p.change, Change::Module(ModuleChange::CreateModule { id, .. }) if id.raw().to_string() == name)
                })
                .unwrap_or_else(|| panic!("{name} missing from {order:?}"))
        };
        assert!(
            position("app.other") < position("app.f(integer)"),
            "{order:?}"
        );
        assert!(position("app.f(integer)") < position("app.a"), "{order:?}");
    }

    /// DEC-1364.1: a literal an OID-alias type reads names the function to
    /// the engine, so a check naming a new function only that way follows its
    /// create, and so does a column whose default does.
    #[test]
    fn a_function_named_only_in_an_oid_alias_literal_is_followed() {
        let mut cs = plan(vec![
            add_column("r", "('app.f(integer)'::regprocedure)::text", false),
            check_of("ck_regproc", "'app.f'::regproc IS NOT NULL"),
            routine("app.f(integer)", "SELECT 1"),
        ]);
        assert_eq!(rebuilds(&mut cs, &BTreeSet::new()), 2);
        let order = names(&cs);
        assert!(order[0].starts_with("create app.f"), "{order:?}");
        assert!(order[1].starts_with("AddColumn"), "{order:?}");
        assert_eq!(order[2], "add check ck_regproc", "{order:?}");

        // A quoted name is read whole inside the literal.
        let mut cs = plan(vec![
            check_of(
                "ck_quoted",
                "'app.\"my func\"(integer)'::regprocedure IS NOT NULL",
            ),
            routine("app.my func(integer)", "SELECT 1"),
        ]);
        assert_eq!(rebuilds(&mut cs, &BTreeSet::new()), 1);
        assert_eq!(names(&cs)[1], "add check ck_quoted", "{:?}", names(&cs));

        // A reserved word is a name, bare, to the OID-alias input.
        let mut cs = plan(vec![
            check_of("ck_reserved", "'select(integer)'::regprocedure IS NOT NULL"),
            routine("public.select(integer)", "SELECT 1"),
        ]);
        assert_eq!(rebuilds(&mut cs, &BTreeSet::new()), 1);
        assert_eq!(names(&cs)[1], "add check ck_reserved", "{:?}", names(&cs));
    }

    /// A function's name in a comment, or as a Unicode identifier's escape
    /// character, is no call: a column whose expression only holds it there
    /// stays ahead of the function, which reads the column, and the plan is
    /// not refused as a cycle (DEC-1364.1).
    #[test]
    fn a_function_named_only_in_a_comment_is_no_call() {
        for (column, function) in [
            (add_column("g", "0 /* app.f(1) */", false), "app.f(integer)"),
            (
                add_column("g", "U&\"_0061\" UESCAPE '_' * 2", true),
                "app._()",
            ),
        ] {
            let mut cs = plan(vec![
                column,
                routine(function, "SELECT g FROM app.t LIMIT 1"),
            ]);
            let before = names(&cs);
            assert_eq!(rebuilds(&mut cs, &BTreeSet::new()), 0);
            assert_eq!(names(&cs), before);
        }
    }

    /// DEC-1364.1: a module naming the table may take its whole column shape
    /// without naming the column, by `*`, a spelled list beside it, or a
    /// positional insert, so it follows a column that moves. A view over
    /// another table keeps its place.
    #[test]
    fn a_module_naming_the_table_follows_a_moved_column() {
        let mut cs = plan(vec![
            add_column("g", "app.f(1)", true),
            new_view("app.a_all", "SELECT * FROM app.t"),
            new_view("app.a_other", "SELECT * FROM app.u"),
            new_view("app.a_spelled", "SELECT id FROM app.t"),
            routine(
                "app.a_writer()",
                "INSERT INTO app.t VALUES (1, 2, 3) RETURNING 1",
            ),
            routine("app.f(integer)", "SELECT 1"),
        ]);
        assert_eq!(rebuilds(&mut cs, &BTreeSet::new()), 1);
        assert_eq!(
            names(&cs),
            [
                "create app.a_other",
                "create app.f(integer)",
                &names(&plan(vec![add_column("g", "app.f(1)", true)]))[0],
                "create app.a_all",
                "create app.a_spelled",
                "create app.a_writer()",
            ]
        );
    }

    /// A module naming another only in a literal, as `regprocedure` reads it
    /// in a `BEGIN ATOMIC` body, still follows it when that one moves after a
    /// column (DEC-1364.1).
    #[test]
    fn a_module_naming_a_moved_module_in_a_literal_follows_it() {
        let mut cs = plan(vec![
            add_column("g", "app.z(1)", true),
            routine("app.a_reader()", "SELECT g FROM app.t LIMIT 1"),
            Change::Module(ModuleChange::CreateModule {
                id: id("app.b_user()"),
                module: Box::new(module(
                    ModuleKind::Function,
                    "() RETURNS text LANGUAGE sql \
                     BEGIN ATOMIC SELECT 'app.a_reader()'::regprocedure::text; END",
                )),
            }),
            routine("app.z(integer)", "SELECT 1"),
        ]);
        assert_eq!(rebuilds(&mut cs, &BTreeSet::new()), 1);
        let at =
            |f: &dyn Fn(&Change) -> bool| cs.changes.iter().position(|p| f(&p.change)).unwrap();
        let created = |name: &str| {
            at(
                &|c| matches!(c, Change::Module(ModuleChange::CreateModule { id: i, .. }) if *i == id(name)),
            )
        };
        let column = at(&|c| matches!(c, Change::Column(ColumnChange::AddColumn { .. })));
        let order = names(&cs);
        assert!(created("app.z(integer)") < column, "{order:?}");
        assert!(column < created("app.a_reader()"), "{order:?}");
        assert!(
            created("app.a_reader()") < created("app.b_user()"),
            "{order:?}"
        );
    }

    /// A `depends_on:` edge holds a module behind what it declares, though its
    /// text names nothing: moved after the column with its reader, it is
    /// moved too. Without the edge it keeps its place.
    #[test]
    fn a_declared_dependency_holds_a_module_behind_a_moved_reader() {
        let changes = || {
            plan(vec![
                add_column("g", "app.f(1)", true),
                routine("app.a_reader()", "SELECT g FROM app.t LIMIT 1"),
                routine("app.b_user()", "SELECT 1"),
                routine("app.f(integer)", "SELECT 1"),
            ])
        };
        let at = |cs: &ChangeSet, name: &str| {
            cs.changes
                .iter()
                .position(
                    |p| matches!(&p.change, Change::Module(ModuleChange::CreateModule { id: i, .. }) if *i == id(name)),
                )
                .unwrap()
        };
        let deps = ModuleDeps::from([(id("app.b_user()"), BTreeSet::from([id("app.a_reader()")]))]);
        let mut cs = changes();
        assert_eq!(
            after_the_rebuilds(
                &mut cs,
                &BTreeSet::new(),
                &deps,
                &pbps_model::Schema::default(),
                pg().as_ref()
            ),
            Ok(1)
        );
        assert!(
            at(&cs, "app.a_reader()") < at(&cs, "app.b_user()"),
            "{:?}",
            names(&cs)
        );

        let mut cs = changes();
        assert_eq!(rebuilds(&mut cs, &BTreeSet::new()), 1);
        assert!(
            at(&cs, "app.b_user()") < at(&cs, "app.f(integer)"),
            "{:?}",
            names(&cs)
        );
        assert!(
            at(&cs, "app.f(integer)") < at(&cs, "app.a_reader()"),
            "{:?}",
            names(&cs)
        );
    }

    /// DEC-1364.1: a function a new column calls, and that reads the column,
    /// is a cycle no order performs. The plan is refused by name with the
    /// two-plan remedy, directly or through a function it calls, and left as
    /// it was. A function that only names the column's table is held to the
    /// same, since naming the table may take its whole column shape.
    #[test]
    fn a_column_calling_a_function_that_reads_it_is_refused_by_name() {
        for changes in [
            vec![
                add_column("g", "app.f(1)", true),
                routine("app.f(integer)", "SELECT g FROM app.t LIMIT 1"),
            ],
            vec![
                add_column("g", "app.f(1)", false),
                routine("app.a_helper()", "SELECT max(g) FROM app.t"),
                Change::Module(ModuleChange::CreateModule {
                    id: id("app.f(integer)"),
                    module: Box::new(module(
                        ModuleKind::Function,
                        "(x integer) RETURNS integer LANGUAGE sql AS $$ SELECT app.a_helper() $$",
                    )),
                }),
            ],
            vec![
                add_column("g", "app.f(1)", false),
                routine("app.f(integer)", "SELECT max(id) FROM app.t"),
            ],
        ] {
            let mut cs = plan(changes);
            let before = names(&cs);
            let why = after_the_rebuilds(
                &mut cs,
                &BTreeSet::new(),
                &ModuleDeps::new(),
                &pbps_model::Schema::default(),
                pg().as_ref(),
            )
            .unwrap_err();
            assert!(why.contains("`app.t.g`"), "{why}");
            assert!(why.contains("`app.f(integer)`"), "{why}");
            assert!(why.contains("two plans"), "{why}");
            assert_eq!(names(&cs), before);
        }
    }

    /// A column added to a partitioned table is added to each partition, so
    /// a view over a partition that a function the column calls reads is the
    /// same cycle: refused by name, not left to bind the partition's old
    /// column shape (#1692 review).
    #[test]
    fn a_column_of_a_partitioned_table_is_read_through_its_partitions() {
        use pbps_model::{PartitionBound, PartitionOf, Schema, Table};
        let mut declared = Schema::default();
        declared.tables.insert(
            TableName::new("app", "t_1"),
            Table {
                partition_of: Some(PartitionOf {
                    parent: TableName::new("app", "t"),
                    bound: PartitionBound::Default,
                    columns: Default::default(),
                }),
                ..Table::default()
            },
        );
        let changes = |over: &str| {
            plan(vec![
                add_column("g", "app.f(1)", false),
                new_view("app.v", &format!("SELECT * FROM {over}")),
                Change::Module(ModuleChange::CreateModule {
                    id: id("app.f(integer)"),
                    module: Box::new(module(
                        ModuleKind::Function,
                        "(x integer) RETURNS integer LANGUAGE sql AS $$ SELECT count(*)::int FROM app.v $$",
                    )),
                }),
            ])
        };
        let mut cs = changes("app.t_1");
        let why = after_the_rebuilds(
            &mut cs,
            &BTreeSet::new(),
            &ModuleDeps::new(),
            &declared,
            pg().as_ref(),
        )
        .unwrap_err();
        assert!(why.contains("`app.t.g`"), "{why}");
        assert!(why.contains("`app.v`"), "{why}");
        // Negative: a view over a table that is no partition of it is free to
        // go ahead, and the column follows the function.
        let mut other = changes("app.u_1");
        assert_eq!(
            after_the_rebuilds(
                &mut other,
                &BTreeSet::new(),
                &ModuleDeps::new(),
                &declared,
                pg().as_ref()
            ),
            Ok(1)
        );
        // Negative: without the declared partition the same plan orders, as
        // before the relation was known.
        let mut unknown = changes("app.t_1");
        assert_eq!(
            after_the_rebuilds(
                &mut unknown,
                &BTreeSet::new(),
                &ModuleDeps::new(),
                &Schema::default(),
                pg().as_ref()
            ),
            Ok(1)
        );
    }

    /// Rows are written before the modules, so a row that writes the column,
    /// or takes its default, cannot follow a function the column calls: the
    /// plan is refused by name. A row that touches neither keeps its place,
    /// and so does every row beside a generated column.
    #[test]
    fn a_row_writing_a_column_that_calls_a_new_function_is_refused() {
        let insert = |row: &[&str], defaults: &[&str]| {
            Change::Row(RowChange::InsertRow {
                table: TableName::new("app", "t"),
                key_column: "id".into(),
                identity_key: false,
                key: pbps_model::RowKey::from("1"),
                row: pbps_model::Row(
                    row.iter()
                        .map(|c| ((*c).into(), pbps_model::Value::Null))
                        .collect(),
                ),
                defaults: defaults
                    .iter()
                    .map(|c| ((*c).into(), "app.f(1)".to_owned()))
                    .collect(),
                types: BTreeMap::new(),
            })
        };
        let ordered = |row: Change| {
            let mut cs = plan(vec![
                add_column("g", "app.f(1)", false),
                row,
                routine("app.f(integer)", "SELECT 1"),
            ]);
            after_the_rebuilds(
                &mut cs,
                &BTreeSet::new(),
                &ModuleDeps::new(),
                &pbps_model::Schema::default(),
                pg().as_ref(),
            )
        };
        let why = ordered(insert(&["g"], &[])).unwrap_err();
        assert!(why.contains("a row this plan writes into `app.t`"), "{why}");
        assert!(
            ordered(insert(&[], &["g"])).is_err(),
            "a row taking its default"
        );
        assert_eq!(
            ordered(insert(&["id"], &[])),
            Ok(1),
            "a row of other columns"
        );
    }

    /// Negatives: no function rebuilt (a view rebuilt, or nothing), and a
    /// default a row the plan inserts takes, which must be in place before
    /// the insert that fills it.
    #[test]
    fn nothing_moves_without_a_rebuilt_function_or_ahead_of_its_rows() {
        let (s, _) = declared();
        for changes in [
            vec![add_check("ck"), alter(&s, "app.v0")],
            vec![add_check("ck")],
        ] {
            let mut cs = plan(changes);
            let before = names(&cs);
            assert_eq!(rebuilds(&mut cs, &BTreeSet::new()), 0);
            assert_eq!(names(&cs), before);
        }
        let mut cs = plan(vec![
            set_default("u"),
            Change::Row(RowChange::InsertRow {
                table: TableName::new("app", "u"),
                key_column: "id".into(),
                identity_key: false,
                key: pbps_model::RowKey::from("1"),
                row: pbps_model::Row::default(),
                defaults: BTreeMap::from([("n".into(), "app.f(1)".to_owned())]),
                types: BTreeMap::new(),
            }),
            add_check("ck"),
            alter(&s, "app.f(integer)"),
        ]);
        assert_eq!(rebuilds(&mut cs, &BTreeSet::new()), 1);
        assert_eq!(
            names(&cs),
            [
                "default n -> Some(\"app.f(1)\")",
                "insert",
                "alter app.f(integer)",
                "add check ck",
            ]
        );
    }

    /// #1030: only a row that takes the default holds it back. An insert
    /// that spells the column and an update of another column take nothing
    /// from it, and it moves; an update that sets the column back to its
    /// default takes it, and it stays.
    #[test]
    fn a_default_is_held_back_only_by_a_row_that_takes_it() {
        let (s, _) = declared();
        let insert = |defaults: &[&str]| {
            Change::Row(RowChange::InsertRow {
                table: TableName::new("app", "u"),
                key_column: "id".into(),
                identity_key: false,
                key: pbps_model::RowKey::from("1"),
                row: pbps_model::Row::default(),
                defaults: defaults
                    .iter()
                    .map(|c| ((*c).into(), "app.f(1)".to_owned()))
                    .collect(),
                types: BTreeMap::new(),
            })
        };
        let update = |column: &str, after: pbps_model::Cell| {
            Change::Row(RowChange::UpdateRow {
                table: TableName::new("app", "u"),
                key_column: "id".into(),
                key: pbps_model::RowKey::from("1"),
                columns: BTreeMap::from([(
                    column.into(),
                    (pbps_model::Cell::Value(pbps_model::Value::Null), after),
                )]),
                unchanged: BTreeMap::new(),
                types: BTreeMap::new(),
                after_types: BTreeMap::new(),
                key_type: None,
            })
        };
        let moved = |write: Change| {
            let mut cs = plan(vec![set_default("u"), write, alter(&s, "app.f(integer)")]);
            rebuilds(&mut cs, &BTreeSet::new()) == 1
        };
        assert!(moved(insert(&[])), "an insert that spells `n`");
        assert!(
            moved(insert(&["other"])),
            "an insert defaulting another column"
        );
        assert!(
            moved(update("other", pbps_model::Cell::Default("0".into()))),
            "an update of another column"
        );
        assert!(
            moved(update(
                "n",
                pbps_model::Cell::Value(pbps_model::Value::Null)
            )),
            "an update that spells `n`"
        );
        assert!(!moved(insert(&["n"])), "an insert that omits `n`");
        assert!(
            !moved(update("n", pbps_model::Cell::Default("app.f(1)".into()))),
            "an update that sets `n` back to its default"
        );
    }

    /// An expression index the weave rebuilds around a function takes its
    /// declared parameters in its `CREATE`, so a change to them the plan
    /// carried is dropped: run beside the rebuild it would alter an index the
    /// plan has dropped, and a staged checkpoint would refuse the plan (#1483
    /// review).
    #[test]
    fn a_woven_index_rebuild_takes_over_its_parameter_change() {
        let (mut s, ids) = declared();
        let t = TableName::new("app", "t");
        s.tables.get_mut(&t).unwrap().indexes.insert(
            "ix_f".into(),
            pbps_model::Index {
                columns: vec![pbps_model::IndexColumn {
                    key: pbps_model::IndexKey::Expression("app.f(id)".into()),
                    descending: false,
                    opclass: None,
                    collation: None,
                    opclass_parameters: Default::default(),
                }],
                include: Vec::new(),
                unique: false,
                filter: None,
                method: Default::default(),
                storage_parameters: [("fillfactor".to_owned(), "80".to_owned())].into(),
                filegroup: None,
            },
        );
        let parameters = Change::Index(IndexChange::SetIndexStorageParameters {
            table: t.clone(),
            target: pbps_model::IndexPart::Index("ix_f".into()),
            method: Default::default(),
            set: [("fillfactor".to_owned(), "80".to_owned())].into(),
            reset: Default::default(),
        });
        let mut cs = plan(vec![parameters, alter(&s, "app.f(integer)")]);
        let found = BTreeMap::from([(
            id("app.f(integer)"),
            vec![part(
                Part::Index("ix_f".into()),
                "index ix_f on table app.t",
            )],
        )]);
        weave(&mut cs, &found, &s, &[&ids], pg().as_ref()).unwrap();
        assert!(
            !cs.changes.iter().any(|p| matches!(
                p.change,
                Change::Index(IndexChange::SetIndexStorageParameters { .. })
            )),
            "{:?}",
            rendered(&cs)
        );
        let added = cs.changes.iter().find_map(|p| {
            if let Change::Index(IndexChange::AddIndex { index, .. }) = &p.change {
                Some(index.storage_parameters.clone())
            } else {
                None
            }
        });
        assert_eq!(
            added,
            Some([("fillfactor".to_owned(), "80".to_owned())].into()),
            "{:?}",
            rendered(&cs)
        );
    }

    /// The case the issue names: a function edit, and a check and a default
    /// the diff never mentioned. Removed before the rebuild, restored after.
    #[test]
    fn a_table_attached_while_its_checks_function_is_rebuilt_takes_its_parents_back() {
        let (mut s, ids) = declared();
        let check = || CheckConstraint {
            expression: "app.f(id) >= 0".into(),
        };
        let mut parent = Table {
            columns: s.tables[&TableName::new("app", "t")].columns.clone(),
            ..Table::default()
        };
        parent.checks.insert("ck".into(), check());
        parent.partition_by = Some(pbps_model::PartitionBy {
            external: false,
            columns: vec!["id".into()],
            strategy: Default::default(),
        });
        s.tables.insert(TableName::new("app", "p"), parent);
        let bound = pbps_model::PartitionBound::Range {
            from: vec![pbps_model::BoundDatum::Value("0".into())],
            to: vec![pbps_model::BoundDatum::Value("10".into())],
        };
        // Declared as the partition it becomes: `ck` is its parent's, and
        // `own`, which calls the same function, its own.
        let partition = Table {
            checks: [("own".into(), check())].into(),
            partition_of: Some(pbps_model::PartitionOf {
                parent: TableName::new("app", "p"),
                bound: bound.clone(),
                columns: Default::default(),
            }),
            ..Table::default()
        };
        s.tables
            .insert(TableName::new("app", "t"), partition.clone());
        let mut cs = plan(vec![
            Change::Partition(PartitionChange::AttachPartition {
                uid: "t_cccccc".parse().unwrap(),
                table: TableName::new("app", "t"),
                parent: TableName::new("app", "p"),
                bound,
                key: Vec::new(),
                shape: Box::new(partition),
                rehearsal: None,
            }),
            alter(&s, "app.f(integer)"),
        ]);
        let on = |table: &str, name: &str| Dependent {
            described: format!("constraint {name} on table {table}"),
            holds: Holds::TablePart {
                table: table.parse().unwrap(),
                part: Part::Check(name.into()),
            },
        };
        let found = BTreeMap::from([(
            id("app.f(integer)"),
            vec![on("app.t", "own"), on("app.t", "ck"), on("app.p", "ck")],
        )]);
        weave(&mut cs, &found, &s, &[&ids], pg().as_ref()).expect("woven");
        let touched: Vec<String> = cs
            .changes
            .iter()
            .filter_map(|p| {
                if let Change::Constraint(ConstraintChange::DropCheck { table, name }) = &p.change {
                    Some(format!(
                        "drop {table} {name}",
                        table = table.shown(),
                        // Preserve raw comparison-label or fixture SQL bytes in test data.
                        name = name.raw(),
                    ))
                } else if let Change::Constraint(ConstraintChange::AddCheck {
                    table, name, ..
                }) = &p.change
                {
                    Some(format!(
                        "add {table} {name}",
                        table = table.shown(),
                        // Preserve raw comparison-label or fixture SQL bytes in test data.
                        name = name.raw(),
                    ))
                } else if let Change::Partition(PartitionChange::AttachPartition { .. }) = &p.change
                {
                    Some("attach".to_owned())
                } else if let Change::Module(ModuleChange::AlterModule { .. }) = &p.change {
                    Some("alter".to_owned())
                } else {
                    None
                }
            })
            .collect();
        // Attached before the rebuild: the parent's drop takes the copy, and
        // its own goes and comes back as any declared check.
        assert_eq!(
            touched,
            [
                "attach",
                "drop app.t own",
                "drop app.p ck",
                "alter",
                "add app.p ck",
                "add app.t own"
            ]
        );
        assert!(unaccounted(&cs, &found, &Partitions::default()).is_empty());
        let woven = cs.changes.len();
        weave(&mut cs, &found, &s, &[&ids], pg().as_ref()).expect("woven again");
        assert_eq!(cs.changes.len(), woven, "a fixed point");
        // Negative: attached after the module's drop, a copy nothing removes
        // is reported for the apply to refuse, not taken for the parent's.
        let late = plan(vec![
            alter(&s, "app.f(integer)"),
            cs.changes
                .iter()
                .find(|p| {
                    matches!(
                        p.change,
                        Change::Partition(PartitionChange::AttachPartition { .. })
                    )
                })
                .unwrap()
                .change
                .clone(),
        ]);
        assert_eq!(
            unaccounted(&late, &found, &Partitions::default()),
            [
                "constraint own on table app.t depends on `app.f(integer)`",
                "constraint ck on table app.t depends on `app.f(integer)`",
                "constraint ck on table app.p depends on `app.f(integer)`"
            ]
        );
        // Negative: without the attach, the same undeclared check is refused.
        let mut alone = plan(vec![alter(&s, "app.f(integer)")]);
        weave(&mut alone, &found, &s, &[&ids], pg().as_ref()).expect_err("not declared");
    }

    /// A rebuilt function a partition's part depends on, while the plan
    /// changes its parent's columns. The engine recurses the parent's change
    /// into the partition, so the parent's `DROP DEFAULT` or drop of the
    /// column releases the part, and its rename renames the column the part
    /// is on; the weave takes each through the relation (DEC-1699.1), where
    /// the interim plan refused them all (#1692).
    /// A parent's check or index a rebuilt function's dependents read on
    /// its partitions is the parent's (#1745 review). A partition this plan
    /// detaches would be given the copy's declared name between the parent's
    /// drop and add, when there is no copy, so the rebuild and the detach
    /// take two plans, by name. A partition dropped goes with its copy, and
    /// without a detach the parent's are woven as any table's.
    #[test]
    fn a_rebuild_while_a_partition_is_detached_is_refused_by_name() {
        let (mut s, ids) = declared();
        let ev = TableName::new("app", "ev");
        let ev_1 = TableName::new("app", "ev_1");
        let mut parent = Table::default();
        parent
            .columns
            .insert("k".into(), Column::new("integer".parse().unwrap()));
        parent.partition_by = Some(pbps_model::PartitionBy {
            external: false,
            columns: vec!["k".into()],
            strategy: Default::default(),
        });
        parent.checks.insert(
            "ev_ck".into(),
            pbps_model::CheckConstraint {
                expression: "app.f(k) > 0".into(),
            },
        );
        s.tables.insert(ev.clone(), parent);
        let found = BTreeMap::from([(
            id("app.f(integer)"),
            vec![Dependent {
                described: "constraint\n\u{1b}[31m\u{202e}\\n名前_ünï on table app.ev".into(),
                holds: Holds::TablePart {
                    table: ev.clone(),
                    part: Part::Check("ev_ck".into()),
                },
            }],
        )]);
        let detach = Change::Partition(PartitionChange::DetachPartition {
            uid: "t_a1b2c3".parse().unwrap(),
            table: ev_1.clone(),
            parent: ev.clone(),
            names: Vec::new(),
            shape: Box::default(),
        });
        let mut cs = plan(vec![alter(&s, "app.f(integer)"), detach]);
        let why = weave(&mut cs, &found, &s, &[&ids], pg().as_ref()).expect_err("refused");
        assert_eq!(
            why,
            r"`app.f(integer)` is rebuilt while this plan detaches app.ev_1 from app.ev, whose constraint\n\u{1b}[31m\u{202e}\\n名前_ünï on table app.ev calls it; rebuild it and detach in separate plans"
        );
        // Negative: the rebuild alone, or with the partition dropped, takes
        // the parent's check down and puts it back on the parent.
        let dropped = Change::Table(TableChange::DropTable {
            uid: "t_a1b2c3".parse().unwrap(),
            name: ev_1.clone(),
            detach_from: Some(ev.clone()),
        });
        for also in [vec![], vec![dropped]] {
            let mut changes = vec![alter(&s, "app.f(integer)")];
            changes.extend(also);
            let mut cs = plan(changes);
            weave(&mut cs, &found, &s, &[&ids], pg().as_ref()).expect("woven");
            assert!(
                cs.changes
                    .iter()
                    .any(|p| matches!(&p.change, Change::Constraint(ConstraintChange::AddCheck { table, name, .. })
                        if *table == ev && name.raw() == "ev_ck")),
                "{:?}",
                cs.changes
            );
        }
    }

    /// #1967: an addition whose text names a function the plan creates waits
    /// for the last function create by a `Lexical` edge, and `settle` puts the
    /// moved ones right after it in the order they had, ahead of what followed
    /// it: the old pass's order (DEC-1967.1). Negative: one naming no
    /// function keeps its place. Settled again, nothing moves.
    #[test]
    fn an_addition_naming_a_created_function_follows_the_last_function_create() {
        let mut cs = plan(vec![
            routine("app.g()", "SELECT 2"),
            check_of("calls_g", "app.g() > 0"),
            check_of("calls_f", "app.f(id) >= 0"),
            check_of("plain", "id > 0"),
            routine("app.f()", "SELECT 1"),
            routine("app.h()", "SELECT 3"),
        ]);
        let order = |cs: &ChangeSet| -> Vec<String> {
            cs.changes
                .iter()
                .map(|p| {
                    if let Change::Constraint(ConstraintChange::AddCheck { name, .. }) = &p.change {
                        name.raw().to_owned()
                    } else {
                        p.change.subject()
                    }
                })
                .collect()
        };
        let moved = after_the_rebuilds(
            &mut cs,
            &BTreeSet::new(),
            &ModuleDeps::new(),
            &Schema::default(),
            pg().as_ref(),
        )
        .unwrap();
        assert_eq!(
            order(&cs),
            [
                "app.g()", "plain", "app.f()", "app.h()", "calls_g", "calls_f"
            ]
        );
        assert_eq!(moved, 2);
        let settled = cs.clone();
        let again = after_the_rebuilds(
            &mut cs,
            &BTreeSet::new(),
            &ModuleDeps::new(),
            &Schema::default(),
            pg().as_ref(),
        )
        .unwrap();
        assert_eq!((again, &cs), (0, &settled));
    }

    /// A partition's drop or detach goes after the updates and deletes of a
    /// table with a foreign key to its parent, which may stop referencing it
    /// (#1553): the drop sinks to right after the last of them, and nothing
    /// else moves. Not where it would pass a change that may need it done: a
    /// partition created over its range, or a row written into its parent.
    /// Nor with no such table, or no row change of one.
    #[test]
    // A test rendering: every other change prints as itself.
    #[allow(clippy::wildcard_enum_match_arm)]
    fn a_partitions_drop_goes_after_the_rows_that_stop_referencing_it() {
        let ev = TableName::new("app", "ev");
        let ev_2025 = TableName::new("app", "ev_2025");
        let r = TableName::new("app", "r");
        let zz = TableName::new("app", "zz");
        let mut s = Schema::default();
        s.tables.insert(ev.clone(), Table::default());
        s.tables.insert(
            ev_2025.clone(),
            Table {
                partition_of: Some(pbps_model::PartitionOf {
                    parent: ev.clone(),
                    bound: pbps_model::PartitionBound::Default,
                    columns: Default::default(),
                }),
                ..Table::default()
            },
        );
        let mut referencing = Table::default();
        referencing.foreign_keys.insert(
            "r_ev".into(),
            pbps_model::ForeignKey {
                columns: vec!["ev_id".into()],
                references_table: ev.clone(),
                references_columns: vec!["id".into()],
                on_delete: Default::default(),
                on_update: Default::default(),
            },
        );
        s.tables.insert(r.clone(), referencing);
        s.tables.insert(zz.clone(), Table::default());
        let drop = Change::Table(TableChange::DropTable {
            uid: Uid::derived(UidKind::Table, "app.ev_2025", 0),
            name: ev_2025.clone(),
            detach_from: Some(ev.clone()),
        });
        let detach = Change::Partition(PartitionChange::DetachPartition {
            uid: Uid::derived(UidKind::Table, "app.ev_2025", 0),
            table: ev_2025.clone(),
            parent: ev.clone(),
            names: Vec::new(),
            shape: Box::default(),
        });
        let delete = |table: &TableName, key: &str| {
            Change::Row(RowChange::DeleteRow {
                table: table.clone(),
                key_column: "id".into(),
                key: pbps_model::RowKey::from(key),
                cause: pbps_model::change::DeleteCause::Undeclared,
                row: BTreeMap::new(),
                dropped: BTreeMap::new(),
                types: BTreeMap::new(),
                after_types: BTreeMap::new(),
                key_type: None,
            })
        };
        let update = |table: &TableName| {
            Change::Row(RowChange::UpdateRow {
                table: table.clone(),
                key_column: "id".into(),
                key: pbps_model::RowKey::from("2"),
                columns: BTreeMap::new(),
                unchanged: BTreeMap::new(),
                types: BTreeMap::new(),
                after_types: BTreeMap::new(),
                key_type: None,
            })
        };
        let insert = |table: &TableName| {
            Change::Row(RowChange::InsertRow {
                table: table.clone(),
                key_column: "id".into(),
                identity_key: false,
                key: pbps_model::RowKey::from("3"),
                row: pbps_model::Row::default(),
                defaults: BTreeMap::new(),
                types: BTreeMap::new(),
            })
        };
        let order = |cs: &ChangeSet| -> Vec<String> {
            cs.changes
                .iter()
                .map(|p| match &p.change {
                    Change::Table(TableChange::DropTable { .. }) => "drop".to_owned(),
                    Change::Partition(PartitionChange::DetachPartition { .. }) => {
                        "detach".to_owned()
                    }
                    Change::Row(RowChange::DeleteRow { table, .. }) => {
                        format!("delete {}", table.name)
                    }
                    Change::Row(RowChange::UpdateRow { table, .. }) => {
                        format!("update {}", table.name)
                    }
                    Change::Row(RowChange::InsertRow { table, .. }) => {
                        format!("insert {}", table.name)
                    }
                    other => other.subject(),
                })
                .collect()
        };
        // The drop and the detach alike, past another table's row and up to
        // the last row change of the referencing table.
        for (leaving, named) in [(drop.clone(), "drop"), (detach, "detach")] {
            let mut cs = plan(vec![
                leaving,
                update(&r),
                insert(&zz),
                delete(&r, "1"),
                delete(&zz, "1"),
            ]);
            after_the_rows_that_leave(&mut cs, &s).unwrap();
            assert_eq!(
                order(&cs),
                ["update r", "insert zz", "delete r", named, "delete zz"]
            );
            // Settled again, nothing moves.
            let settled = cs.clone();
            after_the_rows_that_leave(&mut cs, &s).unwrap();
            assert_eq!(cs, settled);
        }
        // Negative: a partition created between them, or a row written into
        // the parent, is not passed; the class order stands.
        let create = Change::Table(TableChange::CreateTable {
            uid: Uid::derived(UidKind::Table, "app.ev_new", 0),
            name: TableName::new("app", "ev_new"),
            table: Box::default(),
            beside_default: None,
            moves_at_most: None,
        });
        for between in [create, insert(&ev)] {
            let mut cs = plan(vec![drop.clone(), between, delete(&r, "1")]);
            let before = cs.clone();
            after_the_rows_that_leave(&mut cs, &s).unwrap();
            assert_eq!(cs, before);
        }
        // Negative: only another table's rows change, so nothing waits.
        let mut cs = plan(vec![drop.clone(), delete(&zz, "1")]);
        let before = cs.clone();
        after_the_rows_that_leave(&mut cs, &s).unwrap();
        assert_eq!(cs, before);
        // Negative: with no foreign key to the parent, the referencing
        // table's rows are anyone's.
        s.tables.get_mut(&r).unwrap().foreign_keys.clear();
        let mut cs = plan(vec![drop, delete(&r, "1")]);
        let before = cs.clone();
        after_the_rows_that_leave(&mut cs, &s).unwrap();
        assert_eq!(cs, before);
    }

    /// The same for an exclusion (DEC-2448.6): a parent's added exclusion goes ahead of a
    /// partition's own it might take as its clone, by the loose match (the columns, not the
    /// operator or the timing, DEC-1671.1); an own over another column, and a drop, keep
    /// their place.
    #[test]
    #[allow(clippy::wildcard_enum_match_arm)]
    fn a_parents_new_exclusion_goes_ahead_of_the_partition_exclusions_it_could_take() {
        // The frozen oracle predates exclusions, so the relocated pass is called itself.
        let ahead =
            |cs: &mut ChangeSet, s: &Schema, d: &dyn crate::certified_fixture::FixtureEmission| {
                crate::test_planning(cs, |plan| {
                    pbps_diff::order::deployment::before_its_partitions_indexes(plan, s, d)
                })
            };
        let (mut s, _) = declared();
        let ev = TableName::new("app", "ev");
        let ev_1 = TableName::new("app", "ev_1");
        s.tables.insert(
            ev.clone(),
            Table {
                partition_by: Some(pbps_model::PartitionBy {
                    external: false,
                    columns: vec!["k".into()],
                    strategy: Default::default(),
                }),
                ..Table::default()
            },
        );
        s.tables.insert(
            ev_1.clone(),
            Table {
                partition_of: Some(pbps_model::PartitionOf {
                    parent: ev.clone(),
                    bound: pbps_model::PartitionBound::Default,
                    columns: Default::default(),
                }),
                ..Table::default()
            },
        );
        let exclusion_on = |column: &str, operator: &str, timing: pbps_model::ExclusionTiming| {
            Box::new(pbps_model::ExclusionConstraint {
                method: pbps_model::IndexMethod::Gist,
                keys: vec![pbps_model::ExclusionKey {
                    key: pbps_model::IndexColumn::column(column),
                    operator: pbps_model::OperatorRef::symbol(operator).unwrap(),
                }],
                include: Vec::new(),
                filter: None,
                storage_parameters: Default::default(),
                timing,
            })
        };
        let exclusion = |operator: &str, timing| exclusion_on("k", operator, timing);
        let add = |table: &TableName, name: &str, x| {
            Change::Constraint(ConstraintChange::SetExclusion {
                table: table.clone(),
                name: name.into(),
                from: None,
                to: Some(x),
                rehearsal: None,
            })
        };
        let names = |cs: &ChangeSet| -> Vec<String> {
            cs.changes
                .iter()
                .map(|p| match &p.change {
                    Change::Constraint(ConstraintChange::SetExclusion { name, .. }) => {
                        name.raw().to_owned()
                    }
                    other => other.subject(),
                })
                .collect()
        };
        let immediate = pbps_model::ExclusionTiming::Immediate;
        // The own of the same columns, under another timing or another operator, is
        // built after the parent's.
        for own in [
            exclusion("=", pbps_model::ExclusionTiming::DeferrableDeferred),
            exclusion("&&", immediate),
        ] {
            let mut cs = plan(vec![
                add(&ev_1, "own", own),
                add(&ev, "parent", exclusion("=", immediate)),
            ]);
            ahead(&mut cs, &s, pg().as_ref()).unwrap();
            assert_eq!(names(&cs), ["parent", "own"]);
            // Settled again, nothing moves.
            let settled = cs.clone();
            ahead(&mut cs, &s, pg().as_ref()).unwrap();
            assert_eq!(cs, settled);
        }
        // Negative: another column is one the parent's could not take, which keeps
        // its place.
        let mut cs = plan(vec![
            add(&ev_1, "own", exclusion_on("m", "=", immediate)),
            add(&ev, "parent", exclusion("=", immediate)),
        ]);
        let before = cs.clone();
        ahead(&mut cs, &s, pg().as_ref()).unwrap();
        assert_eq!(cs, before);
        // Negative: an index and an exclusion never take one another.
        let mut cs = plan(vec![
            Change::Index(IndexChange::AddIndex {
                table: ev_1.clone(),
                name: "own_ix".into(),
                index: Box::new(pbps_model::Index {
                    columns: vec![pbps_model::IndexColumn::column("k")],
                    include: Vec::new(),
                    unique: false,
                    filter: None,
                    method: pbps_model::IndexMethod::Gist,
                    storage_parameters: Default::default(),
                    filegroup: None,
                }),
                clustered: false,
                rehearsal: None,
            }),
            add(&ev, "parent", exclusion("=", immediate)),
        ]);
        let before = cs.clone();
        ahead(&mut cs, &s, pg().as_ref()).unwrap();
        assert_eq!(cs, before);
        // Negative: a drop of the parent's builds nothing and adopts nothing.
        let mut cs = plan(vec![
            add(&ev_1, "own", exclusion("=", immediate)),
            Change::Constraint(ConstraintChange::SetExclusion {
                table: ev.clone(),
                name: "parent".into(),
                from: Some(exclusion("=", immediate)),
                to: None,
                rehearsal: None,
            }),
        ]);
        let before = cs.clone();
        ahead(&mut cs, &s, pg().as_ref()).unwrap();
        assert_eq!(cs, before);
    }

    /// A partition's own exclusion that the plan drops or replaces, and that a parent's new
    /// one might take, is removed before the parent's add, wherever the passes before left
    /// them: the engine refuses the drop of a constraint the parent's add made an inherited
    /// clone (measured on 18.7). The drop half of a redefinition or a rebuild counts.
    /// Negatives: an own over another column, another table's, and one already ahead keep
    /// their place.
    #[test]
    #[allow(clippy::wildcard_enum_match_arm)]
    fn a_partitions_own_exclusion_the_plan_removes_goes_ahead_of_the_parents_add() {
        let (mut s, _) = declared();
        let ev = TableName::new("app", "ev");
        let ev_1 = TableName::new("app", "ev_1");
        let other = TableName::new("app", "zz");
        s.tables.insert(
            ev.clone(),
            Table {
                partition_by: Some(pbps_model::PartitionBy {
                    external: false,
                    columns: vec!["k".into()],
                    strategy: Default::default(),
                }),
                ..Table::default()
            },
        );
        s.tables.insert(
            ev_1.clone(),
            Table {
                partition_of: Some(pbps_model::PartitionOf {
                    parent: ev.clone(),
                    bound: pbps_model::PartitionBound::Default,
                    columns: Default::default(),
                }),
                ..Table::default()
            },
        );
        s.tables.insert(other.clone(), Table::default());
        let exclusion_on = |column: &str, operator: &str| {
            Box::new(pbps_model::ExclusionConstraint {
                method: pbps_model::IndexMethod::Gist,
                keys: vec![pbps_model::ExclusionKey {
                    key: pbps_model::IndexColumn::column(column),
                    operator: pbps_model::OperatorRef::symbol(operator).unwrap(),
                }],
                include: Vec::new(),
                filter: None,
                storage_parameters: Default::default(),
                timing: pbps_model::ExclusionTiming::Immediate,
            })
        };
        let exclusion = |operator: &str| exclusion_on("k", operator);
        let set = |table: &TableName, name: &str, from, to| {
            Change::Constraint(ConstraintChange::SetExclusion {
                table: table.clone(),
                name: name.into(),
                from,
                to,
                rehearsal: None,
            })
        };
        let add = |table: &TableName, name: &str, operator: &str| {
            set(table, name, None, Some(exclusion(operator)))
        };
        let remove = |table: &TableName, name: &str, operator: &str| {
            set(table, name, Some(exclusion(operator)), None)
        };
        let names = |cs: &ChangeSet| -> Vec<String> {
            cs.changes
                .iter()
                .map(|p| match &p.change {
                    Change::Constraint(ConstraintChange::SetExclusion {
                        table,
                        name,
                        from,
                        ..
                    }) => format!(
                        "{}{}.{}",
                        if from.is_some() { "-" } else { "+" },
                        table.shown(),
                        name.shown()
                    ),
                    other => other.subject(),
                })
                .collect()
        };
        let ahead =
            |cs: &mut ChangeSet, s: &Schema, d: &dyn crate::certified_fixture::FixtureEmission| {
                crate::test_planning(cs, |plan| {
                    pbps_diff::order::deployment::before_its_partitions_indexes(plan, s, d)
                })
            };
        // A drop the passes before left behind the parent's add comes first.
        let mut cs = plan(vec![add(&ev, "parent", "="), remove(&ev_1, "own", "=")]);
        ahead(&mut cs, &s, pg().as_ref()).unwrap();
        assert_eq!(names(&cs), ["-app.ev_1.own", "+app.ev.parent"]);
        // Settled again, nothing moves.
        let settled = cs.clone();
        ahead(&mut cs, &s, pg().as_ref()).unwrap();
        assert_eq!(cs, settled);
        // A redefinition under one name: its drop half goes first, its add half keeps
        // its place after the parent's.
        let mut cs = plan(vec![
            add(&ev, "parent", "="),
            remove(&ev_1, "own", "="),
            add(&ev_1, "own", "&&"),
        ]);
        ahead(&mut cs, &s, pg().as_ref()).unwrap();
        assert_eq!(
            names(&cs),
            ["-app.ev_1.own", "+app.ev.parent", "+app.ev_1.own"]
        );
        // The loose match, not the engine's: one under another operator goes first too.
        let mut cs = plan(vec![add(&ev, "parent", "="), remove(&ev_1, "own", "&&")]);
        ahead(&mut cs, &s, pg().as_ref()).unwrap();
        assert_eq!(names(&cs), ["-app.ev_1.own", "+app.ev.parent"]);
        // Negative: an own over another column, and a drop on a table that is no
        // partition of the parent, keep their place.
        let mut cs = plan(vec![
            add(&ev, "parent", "="),
            set(&ev_1, "own", Some(exclusion_on("m", "=")), None),
            remove(&other, "zz", "="),
        ]);
        let before = cs.clone();
        ahead(&mut cs, &s, pg().as_ref()).unwrap();
        assert_eq!(cs, before);
        // Negative: already ahead, nothing moves.
        let mut cs = plan(vec![remove(&ev_1, "own", "="), add(&ev, "parent", "=")]);
        let before = cs.clone();
        ahead(&mut cs, &s, pg().as_ref()).unwrap();
        assert_eq!(cs, before);
    }

    /// A parent's new index goes ahead of every partition index it could take
    /// as its clone, wherever the passes before left them (#1745 review): the
    /// partition's index sinks to right after it (DEC-1967.2), with what rests
    /// on it between them, a foreign key on a unique one or a replica
    /// identity on it. A partition index the parent's could not take is not
    /// ordered after it.
    #[test]
    fn a_parents_new_index_goes_ahead_of_the_partition_indexes_it_could_take() {
        let (mut s, _) = declared();
        let ev = TableName::new("app", "ev");
        let ev_1 = TableName::new("app", "ev_1");
        let other = TableName::new("app", "zz");
        s.tables.insert(
            ev.clone(),
            Table {
                partition_by: Some(pbps_model::PartitionBy {
                    external: false,
                    columns: vec!["k".into()],
                    strategy: Default::default(),
                }),
                ..Table::default()
            },
        );
        s.tables.insert(
            ev_1.clone(),
            Table {
                partition_of: Some(pbps_model::PartitionOf {
                    parent: ev.clone(),
                    bound: pbps_model::PartitionBound::Default,
                    columns: Default::default(),
                }),
                ..Table::default()
            },
        );
        s.tables.insert(other.clone(), Table::default());
        let add = |table: &TableName, name: &str, column: &str, unique: bool| {
            Change::Index(IndexChange::AddIndex {
                table: table.clone(),
                name: name.into(),
                index: Box::new(pbps_model::Index {
                    columns: vec![pbps_model::IndexColumn::column(column)],
                    include: Vec::new(),
                    unique,
                    filter: None,
                    method: Default::default(),
                    storage_parameters: Default::default(),
                    filegroup: None,
                }),
                clustered: false,
                rehearsal: None,
            })
        };
        let names = |cs: &ChangeSet| -> Vec<String> {
            cs.changes
                .iter()
                .map(|p| {
                    if let Change::Index(IndexChange::AddIndex { name, .. }) = &p.change {
                        name.raw().to_owned()
                    } else {
                        p.change.subject()
                    }
                })
                .collect()
        };
        // The adoptable one, a sibling naming it, an unrelated table's: the
        // parent's goes ahead of the first, the rest keep their order.
        let mut cs = plan(vec![
            add(&ev_1, "own_k", "k", false),
            add(&ev_1, "own_sibling", "m", false),
            add(&other, "z", "k", false),
            add(&ev, "ev_k", "k", false),
        ]);
        before_its_partitions_indexes(&mut cs, &s, pg().as_ref()).unwrap();
        assert_eq!(names(&cs), ["own_sibling", "z", "ev_k", "own_k"]);
        // Settled again, nothing moves.
        let settled = cs.clone();
        before_its_partitions_indexes(&mut cs, &s, pg().as_ref()).unwrap();
        assert_eq!(cs, settled);
        // What rests on an adoptable unique one sinks with it: a foreign key
        // on it, and a replica identity on it.
        let fk_on = |references: &TableName| {
            Change::Constraint(ConstraintChange::AddForeignKey {
                table: other.clone(),
                name: "zz_fk".into(),
                constraint: Box::new(pbps_model::ForeignKey {
                    columns: vec!["k".into()],
                    references_table: references.clone(),
                    references_columns: vec!["k".into()],
                    on_delete: Default::default(),
                    on_update: Default::default(),
                }),
            })
        };
        let identity = Change::TableProperty(TablePropertyChange::SetReplicaIdentity {
            uid: Uid::derived(UidKind::Table, "app.ev_1", 0),
            table: ev_1.clone(),
            to: Some(pbps_model::ReplicaIdentity::Index("own_u".into())),
        });
        let mut cs = plan(vec![
            add(&ev_1, "own_u", "k", true),
            fk_on(&ev_1),
            identity,
            add(&other, "z", "k", false),
            add(&ev, "ev_u", "k", true),
        ]);
        before_its_partitions_indexes(&mut cs, &s, pg().as_ref()).unwrap();
        assert_eq!(
            names(&cs),
            ["z", "ev_u", "own_u", "app.zz", "app.ev_1"],
            "{:?}",
            cs.changes
        );
        // Negative: one the parent's could not take, on another column, keeps
        // its place.
        let mut cs = plan(vec![
            add(&ev_1, "own_m", "m", false),
            add(&ev, "ev_k", "k", false),
        ]);
        let before = cs.clone();
        before_its_partitions_indexes(&mut cs, &s, pg().as_ref()).unwrap();
        assert_eq!(cs, before);
        // Negative: a unique one the parent's could not take, and the foreign
        // key on it, stay as they are.
        let fk = Change::Constraint(ConstraintChange::AddForeignKey {
            table: other.clone(),
            name: "zz_fk".into(),
            constraint: Box::new(pbps_model::ForeignKey {
                columns: vec!["k".into()],
                references_table: ev_1.clone(),
                references_columns: vec!["k".into()],
                on_delete: Default::default(),
                on_update: Default::default(),
            }),
        });
        let mut cs = plan(vec![
            add(&ev_1, "own_u", "k", true),
            fk,
            add(&ev, "ev_k", "k", false),
        ]);
        let before = cs.clone();
        before_its_partitions_indexes(&mut cs, &s, pg().as_ref()).unwrap();
        assert_eq!(cs, before);
        // Negative: already ahead, nothing moves.
        let mut cs = plan(vec![
            add(&ev, "ev_k", "k", false),
            add(&ev_1, "own_k", "k", false),
        ]);
        let before = cs.clone();
        before_its_partitions_indexes(&mut cs, &s, pg().as_ref()).unwrap();
        assert_eq!(cs, before);
        // The loose match, not the engine's (DEC-1671.1): one under another method,
        // with a predicate the parent's lacks, goes after the parent's too.
        let mut loose = add(&ev_1, "own_k", "k", false);
        if let Change::Index(IndexChange::AddIndex { index, .. }) = &mut loose {
            index.method = pbps_model::IndexMethod::Brin;
            index.filter = Some("k > 0".into());
        }
        let mut cs = plan(vec![loose, add(&ev, "ev_k", "k", false)]);
        before_its_partitions_indexes(&mut cs, &s, pg().as_ref()).unwrap();
        assert_eq!(names(&cs), ["ev_k", "own_k"]);
        // A module between them is passed: the partition's index needs
        // nothing it brings, and what it needs ran before it already.
        let mut cs = plan(vec![
            add(&ev_1, "own_k", "k", false),
            alter(&s, "app.f(integer)"),
            add(&ev, "ev_k", "k", false),
        ]);
        before_its_partitions_indexes(&mut cs, &s, pg().as_ref()).unwrap();
        assert_eq!(names(&cs)[1..], ["ev_k", "own_k"], "{:?}", cs.changes);
        // Negative: a module that rests on the partition's index is not
        // carried, since what calls it would not follow: refused, as the
        // hoist refused passing it.
        let function = |name: &str, body: &str| {
            Change::Module(ModuleChange::CreateModule {
                id: id(name),
                module: Box::new(module(
                    ModuleKind::Function,
                    &format!("() RETURNS integer LANGUAGE sql BEGIN ATOMIC {body}; END"),
                )),
            })
        };
        let mut cs = plan(vec![
            add(&ev_1, "own_k", "k", false),
            function("app.a()", "SELECT 'app.own_k'::regclass::oid::integer"),
            function("app.b()", "SELECT app.a()"),
            add(&ev, "ev_k", "k", false),
        ]);
        let why = before_its_partitions_indexes(&mut cs, &s, pg().as_ref()).expect_err("refused");
        assert!(why.contains("would pass a change to app.a()"), "{why}");
        // What the parent's rests on between them stays ahead of it, in its
        // order: the drop that frees its name, and an index its predicate
        // names, with the drop that one's name needs (#1745 review).
        let filtered = |name: &str, filter: &str| {
            let mut c = add(&ev, name, "k", false);
            if let Change::Index(IndexChange::AddIndex { index, .. }) = &mut c {
                index.filter = Some(filter.into());
            }
            c
        };
        let drop = |table: &TableName, name: &str| {
            Change::Index(IndexChange::DropIndex {
                table: table.clone(),
                name: name.into(),
            })
        };
        // The partition's own has a predicate too, which is a match whatever
        // its text.
        let mut own = add(&ev_1, "own_k", "k", false);
        if let Change::Index(IndexChange::AddIndex { index, .. }) = &mut own {
            index.filter = Some("k > 0".into());
        }
        let mut cs = plan(vec![
            own.clone(),
            drop(&other, "named"),
            add(&other, "z", "k", false),
            add(&other, "named", "k", false),
            drop(&ev, "ev_k"),
            filtered("ev_k", "'app.named'::regclass IS NOT NULL"),
        ]);
        before_its_partitions_indexes(&mut cs, &s, pg().as_ref()).unwrap();
        assert_eq!(
            names(&cs),
            ["app.zz", "z", "named", "app.ev", "ev_k", "own_k"],
            "{:?}",
            cs.changes
        );
        // Negative: resting on a partition index it could take is a cycle,
        // refused by name.
        let mut cs = plan(vec![
            own,
            filtered("ev_k", "'app.own_k'::regclass IS NOT NULL"),
        ]);
        let why = before_its_partitions_indexes(&mut cs, &s, pg().as_ref()).expect_err("refused");
        assert!(why.contains("rests on app.ev_1"), "{why}");
    }

    #[test]
    fn a_rebuild_under_a_partition_follows_its_parents_column_changes() {
        let (mut s, mut ids) = declared();
        let ev = TableName::new("app", "ev");
        let ev_1 = TableName::new("app", "ev_1");
        let mut parent = Table::default();
        for c in ["k", "m"] {
            parent
                .columns
                .insert(c.into(), Column::new("integer".parse().unwrap()));
        }
        parent.partition_by = Some(pbps_model::PartitionBy {
            external: false,
            columns: vec!["k".into()],
            strategy: Default::default(),
        });
        s.tables.insert(ev.clone(), parent);
        let partition = |own: &[(&str, &str)]| Table {
            partition_of: Some(pbps_model::PartitionOf {
                parent: ev.clone(),
                bound: pbps_model::PartitionBound::Default,
                columns: own
                    .iter()
                    .map(|(c, d)| {
                        (
                            (*c).into(),
                            pbps_model::PartitionColumn {
                                default: Some((*d).to_owned()),
                                not_null: false,
                            },
                        )
                    })
                    .collect(),
            }),
            ..Table::default()
        };
        s.tables.insert(ev_1.clone(), partition(&[]));
        ids.tables
            .insert(Uid::derived(UidKind::Table, "app.ev_1", 0), ev_1.clone());
        let on_m = |column: &str| {
            BTreeMap::from([(
                id("app.f(integer)"),
                vec![Dependent {
                    described: format!("default value for column {column} of table app.ev_1"),
                    holds: Holds::TablePart {
                        table: ev_1.clone(),
                        part: Part::Default(column.into()),
                    },
                }],
            )])
        };
        let found = on_m("m");
        let partitions = Partitions::of(&s);

        // The parent's default released: its `DROP DEFAULT` takes the
        // partition's copy, before the rebuild, and nothing comes back.
        let released = Change::Column(ColumnChange::AlterColumnDefault {
            uid: "c_a1b2c3".parse().unwrap(),
            column: ColumnRef::new(ev.clone(), "m"),
            from: Some("app.f(1)".into()),
            to: None,
        });
        let mut cs = plan(vec![alter(&s, "app.f(integer)"), released.clone()]);
        weave(&mut cs, &found, &s, &[&ids], pg().as_ref()).expect("woven");
        assert_eq!(
            rendered(&cs),
            ["default m -> None", "alter app.f(integer)"],
            "the parent's release, moved before the rebuild"
        );
        assert!(unaccounted(&cs, &found, &partitions).is_empty());
        // Negative: without the relation the partition's copy is unaccounted
        // for, which is what the interim refusal stood in for.
        assert!(!unaccounted(&cs, &found, &Partitions::default()).is_empty());
        // And the parent's statement stays the parent's: the partition's
        // name in it would drop the partition's default alone.
        assert!(
            matches!(&cs.changes[0].change, Change::Column(ColumnChange::AlterColumnDefault { column, .. })
                if column.table == ev),
            "{:?}",
            cs.changes[0].change
        );

        // The parent's column renamed: the partition's own default on it is
        // taken off under the name that holds before the rename, and put back
        // under the spelling at the restoration boundary. A restoration before
        // the rename must still name m; the rename then carries its default.
        // The connected physical-source test executes both orders.
        let mut renamed = s.clone();
        {
            let p = renamed.tables.get_mut(&ev).unwrap();
            let m = p.columns.shift_remove("m").unwrap();
            p.columns.insert("m2".into(), m);
        }
        renamed
            .tables
            .insert(ev_1.clone(), partition(&[("m2", "app.f(2)")]));
        let rename = Change::Column(ColumnChange::RenameColumn {
            uid: "c_d4e5f6".parse().unwrap(),
            table: ev.clone(),
            table_was: None,
            from: "m".into(),
            to: "m2".into(),
        });
        for (order, expected) in [
            (
                vec![alter(&renamed, "app.f(integer)"), rename.clone()],
                [
                    "default ev_1.m -> None else None",
                    "alter app.f(integer)",
                    "default ev_1.m -> Some(\"app.f(2)\") else None",
                ],
            ),
            (
                vec![rename.clone(), alter(&renamed, "app.f(integer)")],
                [
                    "default ev_1.m2 -> None else None",
                    "alter app.f(integer)",
                    "default ev_1.m2 -> Some(\"app.f(2)\") else None",
                ],
            ),
        ] {
            let mut cs = plan(order);
            weave(&mut cs, &found, &renamed, &[&ids], pg().as_ref()).expect("woven");
            let woven: Vec<String> = rendered(&cs)
                .into_iter()
                .filter(|c| !c.starts_with("RenameColumn"))
                .collect();
            assert_eq!(woven, expected, "{:?}", rendered(&cs));
            assert!(unaccounted(&cs, &found, &Partitions::of(&renamed)).is_empty());
        }

        // The parent's column dropped: the partition's part goes with it,
        // and nothing is put back.
        let mut dropped = s.clone();
        dropped
            .tables
            .get_mut(&ev)
            .unwrap()
            .columns
            .shift_remove("m");
        let drop = Change::Column(ColumnChange::DropColumn {
            uid: "c_a7b8c9".parse().unwrap(),
            column: ColumnRef::new(ev.clone(), "m"),
        });
        let mut cs = plan(vec![drop.clone(), alter(&dropped, "app.f(integer)")]);
        weave(&mut cs, &found, &dropped, &[&ids], pg().as_ref()).expect("woven");
        assert_eq!(
            rendered(&cs).len(),
            2,
            "the drop alone releases it: {:?}",
            rendered(&cs)
        );
        assert!(unaccounted(&cs, &found, &Partitions::of(&dropped)).is_empty());

        // Negative: the parent's change of another column, or of the same
        // column's nullability, leaves the partition's default to the weave
        // as any table's: off before the rebuild and back after it.
        let mut kept = s.clone();
        kept.tables
            .insert(ev_1.clone(), partition(&[("m", "app.f(2)")]));
        let other = Change::Column(ColumnChange::AlterColumnDefault {
            uid: "c_b1c2d3".parse().unwrap(),
            column: ColumnRef::new(ev.clone(), "k"),
            from: None,
            to: Some("0".into()),
        });
        let nullability = Change::Column(ColumnChange::AlterColumnNullability {
            uid: "c_e4f5a6".parse().unwrap(),
            column: ColumnRef::new(ev.clone(), "m"),
            ty: "integer".parse().unwrap(),
            to_nullable: false,
            through_external_partitions: false,
            collation: None,
        });
        for beside in [other, nullability] {
            let mut cs = plan(vec![beside, alter(&kept, "app.f(integer)")]);
            weave(&mut cs, &found, &kept, &[&ids], pg().as_ref()).expect("woven");
            let woven: Vec<String> = rendered(&cs)
                .into_iter()
                .filter(|c| c.contains("ev_1") || c.starts_with("alter"))
                .collect();
            assert_eq!(
                woven,
                [
                    "default ev_1.m -> None else None",
                    "alter app.f(integer)",
                    "default ev_1.m -> Some(\"app.f(2)\") else None",
                ],
                "{:?}",
                rendered(&cs)
            );
        }
    }

    /// A table this plan attaches is a partition on one side of the plan
    /// only, so a parent's `DROP DEFAULT` is not taken to release its
    /// default: the table's own removal is planned, and the apply, which
    /// reads the relation off the baseline where the table is not a partition
    /// yet, accounts for it the same way (#1728 review).
    #[test]
    fn a_table_this_plan_attaches_keeps_its_own_removal_around_a_rebuild() {
        let (mut s, mut ids) = declared();
        let ev = TableName::new("app", "ev");
        let p_1 = TableName::new("app", "p_1");
        let mut parent = Table::default();
        let mut n = Column::new("integer".parse().unwrap());
        n.value_source = pbps_model::ValueSource::Default("app.f(1)".into());
        parent.columns.insert("n".into(), n);
        parent.partition_by = Some(pbps_model::PartitionBy {
            external: false,
            columns: vec!["n".into()],
            strategy: Default::default(),
        });
        s.tables.insert(ev.clone(), parent.clone());
        // The baseline: `p_1` an ordinary table with the same default.
        let mut base = s.clone();
        let mut plain = parent.clone();
        plain.partition_by = None;
        base.tables.insert(p_1.clone(), plain.clone());
        let bound = pbps_model::PartitionBound::Default;
        s.tables.insert(
            p_1.clone(),
            Table {
                partition_of: Some(pbps_model::PartitionOf {
                    parent: ev.clone(),
                    bound: bound.clone(),
                    columns: Default::default(),
                }),
                ..Table::default()
            },
        );
        ids.tables
            .insert(Uid::derived(UidKind::Table, "app.p_1", 0), p_1.clone());
        ids.columns.insert(
            Uid::derived(UidKind::Column, "app.ev.n", 0),
            ColumnRef::new(ev.clone(), "n"),
        );
        let default_on = |table: &TableName| Dependent {
            described: format!(
                "default value for column n of table {table}",
                table = table.shown()
            ),
            holds: Holds::TablePart {
                table: table.clone(),
                part: Part::Default("n".into()),
            },
        };
        // The parent's first, so its `DROP DEFAULT` is in the plan when
        // `p_1`'s is woven.
        let found = BTreeMap::from([(
            id("app.f(integer)"),
            vec![default_on(&ev), default_on(&p_1)],
        )]);
        let attach = Change::Partition(PartitionChange::AttachPartition {
            uid: Uid::derived(UidKind::Table, "app.p_1", 0),
            table: p_1.clone(),
            parent: ev.clone(),
            bound,
            key: Vec::new(),
            shape: Box::new(plain),
            rehearsal: None,
        });
        let mut cs = plan(vec![attach, alter(&s, "app.f(integer)")]);
        weave(&mut cs, &found, &s, &[&ids], pg().as_ref()).expect("woven");
        let names = rendered(&cs);
        let at = |name: &str| {
            names
                .iter()
                .position(|n| n.starts_with(name))
                .unwrap_or_else(|| panic!("{name} in {names:?}"))
        };
        assert!(
            at("default p_1.n -> None") < at("alter app.f(integer)"),
            "{names:?}"
        );
        assert!(
            unaccounted(&cs, &found, &standing_partitions(&base, &cs)).is_empty(),
            "{names:?}"
        );
        // Negative: a partition standing through the plan is released by the
        // parent's `DROP DEFAULT`, and adds nothing of its own.
        assert_eq!(
            standing_partitions(&s, &cs).parent(&p_1),
            None,
            "the attached table is not standing"
        );
        assert_eq!(
            Partitions::of(&s).parent(&p_1),
            Some(&ev),
            "the declarations alone call it a partition"
        );
    }

    #[test]
    fn a_rebuilt_functions_check_and_default_go_before_it_and_come_back_after() {
        let (s, ids) = declared();
        let mut cs = plan(vec![alter(&s, "app.f(integer)")]);
        let found = BTreeMap::from([(
            id("app.f(integer)"),
            vec![
                part(Part::Check("ck".into()), "constraint ck on table app.t"),
                part(
                    Part::Default("n".into()),
                    "default value for column n of table app.t",
                ),
            ],
        )]);
        let added = weave(&mut cs, &found, &s, &[&ids], pg().as_ref()).unwrap();
        assert_eq!(added, 4);
        assert_eq!(
            rendered(&cs),
            [
                "drop check ck",
                "default n -> None",
                "alter app.f(integer)",
                "default n -> Some(\"app.f(1)\")",
                "add check ck",
            ]
        );
        assert!(unaccounted(&cs, &found, &Partitions::default()).is_empty());
        // Every change carries the dialect's own risks: saved-plan
        // verification recomputes them and would refuse any other answer.
        for p in &cs.changes {
            assert_eq!(p.risks, pg().change_risks(&p.change), "{:?}", p.change);
        }
    }

    /// A function rebuilt in place sinks after the expression change that
    /// releases its generated column, and the check it restores goes with
    /// it: the final order keeps each restoration after the rebuild, so the
    /// check never runs against the function's drop (#1958 review).
    #[test]
    fn a_rebuild_sunk_after_a_release_keeps_its_restorations_after_it() {
        let (s, _) = declared();
        let ids = IdsFile::default();
        let mut cs = plan(vec![
            alter(&s, "app.f(integer)"),
            Change::Column(ColumnChange::AlterColumnExpression {
                uid: "c_d4e5f6".parse().unwrap(),
                column: TableName::new("app", "t").column("g"),
                from: "app.f(id)".into(),
                to: "id * 2".into(),
            }),
        ]);
        let found = BTreeMap::from([(
            id("app.f(integer)"),
            vec![
                part(Part::Check("ck".into()), "constraint ck on table app.t"),
                part(
                    Part::Generated("g".into()),
                    "generation expression for column g of table app.t",
                ),
            ],
        )]);
        weave(&mut cs, &found, &s, &[&ids], pg().as_ref()).unwrap();
        let order = rendered(&cs);
        let at = |needle: &str| order.iter().position(|c| c.starts_with(needle)).unwrap();
        assert!(
            at("drop check ck") < at("alter app.f(integer)"),
            "{order:?}"
        );
        assert!(
            at("AlterColumnExpression") < at("alter app.f(integer)"),
            "{order:?}"
        );
        assert!(at("alter app.f(integer)") < at("add check ck"), "{order:?}");
        // And the woven plan is a fixed point.
        let again = rendered(&cs);
        weave(&mut cs, &found, &s, &[&ids], pg().as_ref()).unwrap();
        assert_eq!(rendered(&cs), again);
    }

    #[test]
    fn dependency_provenance_keeps_raw_sources_and_shown_reasons() {
        for (part, shown) in [
            ("x\n\u{1b}[31m\u{202e}名前", r"x\n\u{1b}[31m\u{202e}名前"),
            (
                r"x\n\u{1b}[31m\u{202e}名前",
                r"x\\n\\u{1b}[31m\\u{202e}名前",
            ),
            ("名前_ünï", "名前_ünï"),
        ] {
            let raw = format!("app.{part}");
            let root = ModuleId::Named(pbps_model::ObjectName::new("app", part));
            let child =
                ModuleId::Named(pbps_model::ObjectName::new("app", format!("child_{part}")));
            let child_raw = format!("app.child_{part}");
            let description = format!("view {child_raw}");
            let child_shown = format!("view app.child_{shown}");
            let mut schema = Schema::default();
            for id in [&root, &child] {
                schema
                    .modules
                    .insert(id.clone(), module(ModuleKind::View, "SELECT 1 AS id"));
            }
            let found = [(
                root.clone(),
                vec![Dependent {
                    described: description.clone(),
                    holds: Holds::Module(child.clone()),
                }],
            )]
            .into();
            for split in [false, true] {
                let mut edits = vec![Change::Module(ModuleChange::AlterModule {
                    id: root.clone(),
                    module: Box::new(schema.modules[&root].clone()),
                })];
                if split {
                    edits.push(Change::Module(ModuleChange::AlterModule {
                        id: child.clone(),
                        module: Box::new(schema.modules[&child].clone()),
                    }));
                }
                let mut cs = plan(edits);
                weave(&mut cs, &found, &schema, &[], pg().as_ref()).unwrap();
                let origins = crate::report::origins(&cs);
                assert_eq!(origins.len(), 2);
                for origin in &origins {
                    assert_eq!(
                        origin.source,
                        if split { &child_raw } else { &raw }.as_str()
                    );
                    let expected = if split {
                        format!("{child_shown} depends on `app.{shown}`")
                    } else {
                        let suffix = if origin.role == "teardown" {
                            "drops"
                        } else {
                            "rebuilds"
                        };
                        format!("{child_shown} depends on `app.{shown}`, which this plan {suffix}")
                    };
                    assert_eq!(origin.reason, expected);
                    let report = crate::report::changes(&cs);
                    assert!(report.contains(&format!("{expected}\n")), "{report:?}");
                }
                let json = serde_json::to_value(&origins).unwrap();
                assert_eq!(
                    json[0]["source"],
                    if split { &child_raw } else { &raw }.as_str()
                );
                assert_eq!(json[0]["reason"], origins[0].reason);
                assert_eq!(found[&root][0].described, description);
                let once = cs.clone();
                weave(&mut cs, &found, &schema, &[], pg().as_ref()).unwrap();
                assert_eq!(cs, once, "shown prose must not become a new identity");
            }
        }
    }

    /// A chain of views over a rebuilt view: dropped deepest first, created
    /// back in reverse (DECISIONS 311).
    #[test]
    fn views_over_a_rebuilt_view_are_dropped_deepest_first_and_created_in_reverse() {
        let (s, ids) = declared();
        let mut cs = plan(vec![alter(&s, "app.v0")]);
        let found = BTreeMap::from([(id("app.v0"), vec![view("app.v2"), view("app.v1")])]);
        weave(&mut cs, &found, &s, &[&ids], pg().as_ref()).unwrap();
        assert_eq!(
            rendered(&cs),
            [
                "drop app.v2",
                "drop app.v1",
                "alter app.v0",
                "create app.v1",
                "create app.v2"
            ]
        );
    }

    /// What the plan already does to a dependent is moved, not duplicated: a
    /// view the declarations drop goes before the function under it, and a
    /// view they edit is split into its drop and its create.
    #[test]
    fn a_dependent_the_plan_already_changes_is_moved_or_split_not_duplicated() {
        let (mut s, ids) = declared();
        s.modules.remove(&id("app.v2"));
        let mut cs = plan(vec![
            alter(&s, "app.v0"),
            alter(&s, "app.v1"),
            Change::Module(ModuleChange::DropModule {
                id: id("app.v2"),
                kind: ModuleKind::View,
            }),
        ]);
        let found = BTreeMap::from([(id("app.v0"), vec![view("app.v2"), view("app.v1")])]);
        weave(&mut cs, &found, &s, &[&ids], pg().as_ref()).unwrap();
        assert_eq!(
            rendered(&cs),
            [
                "drop app.v2",
                "drop app.v1",
                "alter app.v0",
                "create app.v1"
            ]
        );
    }

    /// Weaving a woven plan changes nothing, which is what lets the apply ask
    /// the same question of the saved plan.
    #[test]
    fn a_woven_plan_is_a_fixed_point() {
        let (s, ids) = declared();
        let mut cs = plan(vec![alter(&s, "app.f(integer)"), alter(&s, "app.v0")]);
        let found = BTreeMap::from([
            (
                id("app.f(integer)"),
                vec![part(
                    Part::Check("ck".into()),
                    "constraint ck on table app.t",
                )],
            ),
            (id("app.v0"), vec![view("app.v2"), view("app.v1")]),
        ]);
        weave(&mut cs, &found, &s, &[&ids], pg().as_ref()).unwrap();
        let once = rendered(&cs);
        assert_eq!(
            weave(&mut cs, &found, &s, &[&ids], pg().as_ref()).unwrap(),
            0
        );
        assert_eq!(rendered(&cs), once);
        assert!(unaccounted(&cs, &found, &Partitions::default()).is_empty());
    }

    /// The refusals, each with its name: an object this project does not
    /// declare, one the model cannot represent, and a declared dependent of a
    /// module the plan drops for good.
    #[test]
    fn a_dependent_the_plan_cannot_account_for_refuses_it_by_name() {
        let (s, ids) = declared();
        let rebuild = || plan(vec![alter(&s, "app.v0")]);

        let found = BTreeMap::from([(id("app.v0"), vec![view("public.late")])]);
        let e = weave(&mut rebuild(), &found, &s, &[&ids], pg().as_ref()).unwrap_err();
        assert!(
            e.contains("view public.late") && e.contains("does not declare it"),
            "{e}"
        );

        let odd = Dependent {
            described: "index ix on table app.t".into(),
            holds: Holds::Unrepresentable("an expression index".into()),
        };
        let found = BTreeMap::from([(id("app.v0"), vec![odd])]);
        let e = weave(&mut rebuild(), &found, &s, &[&ids], pg().as_ref()).unwrap_err();
        assert!(e.contains("index ix on table app.t"), "{e}");

        // A declared partition's default on a column neither it nor its
        // parent declares a default for: the declarations do not hold it
        // (#1588), as one on a table they do not declare.
        let mut with_partition = s.clone();
        with_partition.tables.insert(
            TableName::new("app", "t_1"),
            Table {
                partition_of: Some(pbps_model::PartitionOf {
                    parent: TableName::new("app", "t"),
                    bound: pbps_model::PartitionBound::Default,
                    columns: Default::default(),
                }),
                ..Table::default()
            },
        );
        let default_on = |table: &str| Dependent {
            described: format!("default value for column v of table app.{table}"),
            holds: Holds::TablePart {
                table: TableName::new("app", table),
                part: Part::Default("v".into()),
            },
        };
        let found = BTreeMap::from([(id("app.v0"), vec![default_on("t_1")])]);
        let e = weave(
            &mut rebuild(),
            &found,
            &with_partition,
            &[&ids],
            pg().as_ref(),
        )
        .unwrap_err();
        assert!(
            e.contains("column v of table app.t_1") && e.contains("does not declare it"),
            "{e}"
        );
        let found = BTreeMap::from([(id("app.v0"), vec![default_on("other")])]);
        let e = weave(
            &mut rebuild(),
            &found,
            &with_partition,
            &[&ids],
            pg().as_ref(),
        )
        .unwrap_err();
        assert!(e.contains("does not declare it"), "{e}");

        let mut gone = plan(vec![Change::Module(ModuleChange::DropModule {
            id: id("app.f(integer)"),
            kind: ModuleKind::Function,
        })]);
        let found = BTreeMap::from([(
            id("app.f(integer)"),
            vec![part(
                Part::Check("ck".into()),
                "constraint ck on table app.t",
            )],
        )]);
        let e = weave(&mut gone, &found, &s, &[&ids], pg().as_ref()).unwrap_err();
        assert!(
            e.contains("constraint ck") && e.contains("kept by the declarations"),
            "{e}"
        );
    }

    /// A function rebuilt under a partitioned table's default (#1588). Every
    /// partition holds a default row on the column, the parent's copy or its
    /// own, and each that calls the function is taken off before its drop and
    /// put back after its create: the copy as its parent's, the own as its
    /// own. The parent's, set again, reaches every partition, so each
    /// partition's own default follows it, one that calls nothing of the
    /// function's included.
    #[test]
    fn a_partitions_default_is_released_and_set_again_after_its_parents() {
        let (mut s, mut ids) = declared();
        let t = TableName::new("app", "t");
        s.tables.get_mut(&t).unwrap().partition_by = Some(pbps_model::PartitionBy {
            external: false,
            columns: vec!["id".into()],
            strategy: Default::default(),
        });
        let partition = |own: Option<&str>| Table {
            partition_of: Some(pbps_model::PartitionOf {
                parent: t.clone(),
                bound: pbps_model::PartitionBound::Default,
                columns: own
                    .map(|default| {
                        (
                            "n".into(),
                            pbps_model::PartitionColumn {
                                default: Some(default.to_owned()),
                                not_null: false,
                            },
                        )
                    })
                    .into_iter()
                    .collect(),
            }),
            ..Table::default()
        };
        for (name, own) in [("t_1", None), ("t_2", Some("app.f(2)")), ("t_3", Some("5"))] {
            let name = TableName::new("app", name);
            s.tables.insert(name.clone(), partition(own));
            ids.tables.insert(
                Uid::derived(UidKind::Table, &name.raw().to_string(), 0),
                name,
            );
        }
        let default_on = |table: &str| Dependent {
            described: format!("default value for column n of table app.{table}"),
            holds: Holds::TablePart {
                table: TableName::new("app", table),
                part: Part::Default("n".into()),
            },
        };
        // The engine's order: each row that calls the function, `t_3`'s not.
        let found = BTreeMap::from([(
            id("app.f(integer)"),
            vec![default_on("t_2"), default_on("t"), default_on("t_1")],
        )]);
        let mut cs = plan(vec![alter(&s, "app.f(integer)")]);
        weave(&mut cs, &found, &s, &[&ids], pg().as_ref()).unwrap();
        assert_eq!(
            after_their_parents_defaults(&mut cs, &s, &[&ids], pg().as_ref()),
            Ok(1)
        );
        let names = rendered(&cs);
        let at = |name: &str| {
            names
                .iter()
                .position(|n| n == name)
                .unwrap_or_else(|| panic!("{name} in {names:?}"))
        };
        // One `ALTER` here, a drop and a create when emitted (ADR-0009 §3).
        let rebuilt = at("alter app.f(integer)");
        for released in ["default n -> None", "default t_2.n -> None else None"] {
            assert!(at(released) < rebuilt, "{names:?}");
        }
        // The copy goes with the parent's `DROP DEFAULT`, which the engine
        // recurses into `t_1`: nothing of `t_1`'s own is added for it
        // (DEC-1699.1).
        assert!(
            !names.iter().any(|n| n == "default t_1.n -> None else None"),
            "{names:?}"
        );
        // The copy back as its parent's, which the parent's own sets too.
        assert!(
            at("default t_1.n -> None else Some(\"app.f(1)\")") > rebuilt,
            "{names:?}"
        );
        let parents = at("default n -> Some(\"app.f(1)\")");
        assert!(parents > rebuilt, "{names:?}");
        // Its own, after the parent's: the one that calls the function, and
        // the one that does not, which the parent's overwrote.
        assert_eq!(
            names[parents + 1..],
            [
                "default t_3.n -> Some(\"5\") else Some(\"app.f(1)\")",
                "default t_2.n -> Some(\"app.f(2)\") else Some(\"app.f(1)\")",
            ],
            "{names:?}"
        );

        // Negative: without a parent's default set, no partition's is set
        // again.
        let mut own_only = plan(vec![alter(&s, "app.f(integer)")]);
        let found = BTreeMap::from([(id("app.f(integer)"), vec![default_on("t_2")])]);
        weave(&mut own_only, &found, &s, &[&ids], pg().as_ref()).unwrap();
        assert_eq!(
            after_their_parents_defaults(&mut own_only, &s, &[&ids], pg().as_ref()),
            Ok(0)
        );
    }

    /// The apply's question, of a plan that does not remove a dependent before
    /// the drop: it is named, and nothing is added.
    #[test]
    fn a_saved_plan_missing_a_removal_names_the_dependent() {
        let (s, _) = declared();
        let cs = plan(vec![alter(&s, "app.v0")]);
        let found = BTreeMap::from([(id("app.v0"), vec![view("public.late")])]);
        let left = unaccounted(&cs, &found, &Partitions::default());
        assert_eq!(left, ["view public.late depends on `app.v0`"]);
        // And a module with no dependents needs nothing.
        let none = BTreeMap::from([(id("app.v0"), Vec::new())]);
        assert!(unaccounted(&cs, &none, &Partitions::default()).is_empty());
    }

    /// A plan that renames the table and the column while rebuilding the
    /// function their check and default call. The catalog names them as the
    /// database does now; the declarations and every change after the renames
    /// name them as the plan leaves them. Matched and written in the name that
    /// holds at each position, the dependents are still the declared ones.
    #[test]
    // Every other change is simply not one this test reads a name from.
    #[allow(clippy::wildcard_enum_match_arm)]
    fn a_dependent_is_named_through_the_plans_own_renames() {
        let (mut s, mut ids) = declared();
        let mut t = s.tables.remove(&TableName::new("app", "t")).unwrap();
        let n = t.columns.shift_remove("n").unwrap();
        t.columns.insert("m".into(), n);
        s.tables.insert(TableName::new("app", "u"), t);
        let uid = ids.columns.keys().next().unwrap().clone();
        ids.columns
            .insert(uid.clone(), ColumnRef::new(TableName::new("app", "u"), "m"));
        let mut cs = plan(vec![
            Change::Table(TableChange::RenameTable {
                uid: Uid::derived(UidKind::Table, "app.t", 0),
                from: TableName::new("app", "t"),
                to: TableName::new("app", "u"),
                defaults: Vec::new(),
            }),
            Change::Column(ColumnChange::RenameColumn {
                uid,
                table: TableName::new("app", "u"),
                from: "n".into(),
                to: "m".into(),
                table_was: None,
            }),
            alter(&s, "app.f(integer)"),
        ]);
        let found = BTreeMap::from([(
            id("app.f(integer)"),
            vec![
                part(Part::Check("ck".into()), "constraint ck on table app.t"),
                part(
                    Part::Default("n".into()),
                    "default value for column n of table app.t",
                ),
            ],
        )]);
        weave(&mut cs, &found, &s, &[&ids], pg().as_ref()).unwrap();
        let tables: Vec<String> = cs
            .changes
            .iter()
            .filter_map(|p| match &p.change {
                Change::Constraint(ConstraintChange::DropCheck { table, .. })
                | Change::Constraint(ConstraintChange::AddCheck { table, .. }) => {
                    Some(table.raw().to_string())
                }
                Change::Column(ColumnChange::AlterColumnDefault { column, .. }) => {
                    Some(column.raw().to_string())
                }
                _ => None,
            })
            .collect();
        assert_eq!(
            tables,
            ["app.u", "app.u.m", "app.u.m", "app.u"],
            "{:?}",
            rendered(&cs)
        );
        assert!(unaccounted(&cs, &found, &Partitions::default()).is_empty());
        assert_eq!(
            weave(&mut cs, &found, &s, &[&ids], pg().as_ref()).unwrap(),
            0
        );
    }

    /// A plan that drops the table owning a dependent before the module goes
    /// (`DropTable` sorts before `AlterModule`) has already removed it: no
    /// removal is synthesized for an object that is gone by then, and none is
    /// restored.
    #[test]
    fn a_dependent_whose_table_the_plan_drops_first_is_already_accounted_for() {
        let (mut s, ids) = declared();
        s.tables.remove(&TableName::new("app", "t"));
        let mut cs = plan(vec![
            Change::Table(TableChange::DropTable {
                uid: Uid::derived(UidKind::Table, "app.t", 0),
                name: TableName::new("app", "t"),
                detach_from: None,
            }),
            alter(&s, "app.f(integer)"),
        ]);
        let found = BTreeMap::from([(
            id("app.f(integer)"),
            vec![part(
                Part::Check("ck".into()),
                "constraint ck on table app.t",
            )],
        )]);
        assert_eq!(
            weave(&mut cs, &found, &s, &[&ids], pg().as_ref()).unwrap(),
            0
        );
        assert_eq!(cs.changes.len(), 2, "{:?}", rendered(&cs));
        assert!(unaccounted(&cs, &found, &Partitions::default()).is_empty());
    }

    /// The declared views a rebuild meets and the plan does not touch are the
    /// ones handed back to the differ to rebuild; one the plan already edits,
    /// an undeclared one and a table part are not.
    #[test]
    fn only_untouched_declared_modules_are_handed_back_to_the_differ() {
        let (s, _) = declared();
        let cs = plan(vec![alter(&s, "app.v0"), alter(&s, "app.v1")]);
        let found = BTreeMap::from([(
            id("app.v0"),
            vec![
                view("app.v2"),
                view("app.v1"),
                view("public.late"),
                part(Part::Check("ck".into()), "constraint ck on table app.t"),
            ],
        )]);
        let back: Vec<String> = untouched_module_dependents(&cs, &found, &s)
            .iter()
            .map(|id| id.raw().to_string())
            .collect();
        assert_eq!(back, ["app.v2"]);
    }

    /// #947: a declared view still calling a function the plan drops for
    /// good is not handed back to be rebuilt around it (the rebuild would
    /// create the view against nothing); `weave` refuses the plan and names
    /// it. Control: the same view beside a function the plan rebuilds is
    /// handed back as before.
    #[test]
    fn a_kept_dependent_of_a_function_dropped_for_good_is_refused_not_rebuilt() {
        let (s, ids) = declared();
        let mut dependent = view("app.v0");
        dependent.described = "view app.v0\n\u{1b}[31m\u{202e}\\n名前_ünï".into();
        let found = BTreeMap::from([(id("app.f(integer)"), vec![dependent])]);
        let drop = || {
            Change::Module(ModuleChange::DropModule {
                id: id("app.f(integer)"),
                kind: ModuleKind::Function,
            })
        };

        let mut cs = plan(vec![drop()]);
        assert!(untouched_module_dependents(&cs, &found, &s).is_empty());
        let refused = weave(&mut cs, &found, &s, &[&ids], pg().as_ref()).unwrap_err();
        assert_eq!(
            refused,
            "`app.f(integer)` is dropped by this plan, and view app.v0\\n\\u{1b}[31m\\u{202e}\\\\n名前_ünï depends on it and is kept by \
             the declarations. Remove the dependency from its declaration, or keep \
             `app.f(integer)`, and plan again."
        );
        assert_eq!(
            found[&id("app.f(integer)")][0].described,
            "view app.v0\n\u{1b}[31m\u{202e}\\n名前_ünï"
        );

        let rebuilt = plan(vec![alter(&s, "app.f(integer)")]);
        let back: Vec<String> = untouched_module_dependents(&rebuilt, &found, &s)
            .iter()
            .map(|id| id.raw().to_string())
            .collect();
        assert_eq!(back, ["app.v0"]);

        // The same view also on a module the plan rebuilds: it is still on
        // the dropped function, and not handed back through the other root
        // (#1069 review). `weave` refuses it.
        let both = BTreeMap::from([
            (id("app.f(integer)"), vec![view("app.v0")]),
            (id("app.v1"), vec![view("app.v0")]),
        ]);
        let mut cs = plan(vec![drop(), alter(&s, "app.v1")]);
        assert!(untouched_module_dependents(&cs, &both, &s).is_empty());
        let refused = weave(&mut cs, &both, &s, &[&ids], pg().as_ref()).unwrap_err();
        assert!(refused.contains("view app.v0"), "{refused}");
    }

    /// A view over an edited view is rebuilt around the edit even when the
    /// edit stops the first view calling a function the plan drops for good:
    /// its path to the function goes through the edited view, which the plan
    /// cuts (#1069 review). Refusing it would turn a valid plan away.
    #[test]
    fn a_view_whose_path_to_a_dropped_function_the_plan_cuts_is_rebuilt() {
        let (s, ids) = declared();
        // Transitive and deepest first, as `modules::dependents` answers.
        let found = BTreeMap::from([
            (id("app.f(integer)"), vec![view("app.v2"), view("app.v1")]),
            (id("app.v1"), vec![view("app.v2")]),
        ]);
        let drop = Change::Module(ModuleChange::DropModule {
            id: id("app.f(integer)"),
            kind: ModuleKind::Function,
        });
        let cs = plan(vec![drop.clone(), alter(&s, "app.v1")]);
        let back: Vec<String> = untouched_module_dependents(&cs, &found, &s)
            .iter()
            .map(|id| id.raw().to_string())
            .collect();
        assert_eq!(back, ["app.v2"]);
        // What `rediff` returns with `v2` rebuilt, woven without refusal.
        let mut cs = plan(vec![drop, alter(&s, "app.v1"), alter(&s, "app.v2")]);
        weave(&mut cs, &found, &s, &[&ids], pg().as_ref()).expect("a valid plan");
    }

    /// A plan that drops a function and replaces the table its check lives on
    /// (a new uid under the same name) does not keep the old check: the
    /// declared `ck` belongs to the new table and comes with its creation.
    /// The old one is removed before the function goes; nothing is restored,
    /// and the plan is not refused.
    #[test]
    fn a_dependent_whose_owner_the_plan_replaces_is_not_kept() {
        let (s, ids) = declared();
        let mut cs = plan(vec![
            Change::Module(ModuleChange::DropModule {
                id: id("app.f(integer)"),
                kind: ModuleKind::Function,
            }),
            Change::Table(TableChange::DropTable {
                uid: Uid::derived(UidKind::Table, "app.t", 0),
                name: TableName::new("app", "t"),
                detach_from: None,
            }),
            Change::Table(TableChange::CreateTable {
                uid: Uid::derived(UidKind::Table, "app.t", 1),
                name: TableName::new("app", "t"),
                table: Box::new(s.tables[&TableName::new("app", "t")].clone()),
                beside_default: None,
                moves_at_most: None,
            }),
        ]);
        let found = BTreeMap::from([(
            id("app.f(integer)"),
            vec![part(
                Part::Check("ck".into()),
                "constraint ck on table app.t",
            )],
        )]);
        weave(&mut cs, &found, &s, &[&ids], pg().as_ref()).unwrap();
        let shape = rendered(&cs);
        assert_eq!(shape[0], "drop check ck", "{shape:?}");
        assert_eq!(shape[1], "drop app.f(integer)", "{shape:?}");
        assert!(!shape.iter().any(|c| c == "add check ck"), "{shape:?}");
        assert!(unaccounted(&cs, &found, &Partitions::default()).is_empty());
    }

    /// A plan that drops a function for good, renames the table, and edits
    /// the check so it no longer calls the function: the differ puts the
    /// check's removal after the rename, and moving it before the function's
    /// drop puts it before the rename too, where the table has its old name.
    /// It is written in that name, so the plan is not refused and its SQL
    /// names a table that exists.
    #[test]
    // A test's catch-all: any other change first is the failure it reports.
    #[allow(clippy::wildcard_enum_match_arm)]
    fn a_removal_moved_before_a_rename_is_written_in_the_old_name() {
        let (mut s, ids) = declared();
        let mut t = s.tables.remove(&TableName::new("app", "t")).unwrap();
        t.checks.insert(
            "ck".into(),
            CheckConstraint {
                expression: "id >= 0".into(),
            },
        );
        s.tables.insert(TableName::new("app", "u"), t.clone());
        s.modules.remove(&id("app.f(integer)"));
        let mut cs = plan(vec![
            Change::Module(ModuleChange::DropModule {
                id: id("app.f(integer)"),
                kind: ModuleKind::Function,
            }),
            Change::Table(TableChange::RenameTable {
                uid: Uid::derived(UidKind::Table, "app.t", 0),
                from: TableName::new("app", "t"),
                to: TableName::new("app", "u"),
                defaults: Vec::new(),
            }),
            Change::Constraint(ConstraintChange::DropCheck {
                table: TableName::new("app", "u"),
                name: "ck".into(),
            }),
            Change::Constraint(ConstraintChange::AddCheck {
                table: TableName::new("app", "u"),
                name: "ck".into(),
                constraint: t.checks["ck"].clone(),
            }),
        ]);
        let found = BTreeMap::from([(
            id("app.f(integer)"),
            vec![part(
                Part::Check("ck".into()),
                "constraint ck on table app.t",
            )],
        )]);
        weave(&mut cs, &found, &s, &[&ids], pg().as_ref()).unwrap();
        match &cs.changes[0].change {
            Change::Constraint(ConstraintChange::DropCheck { table, name }) => {
                assert_eq!(table.raw().to_string(), "app.t");
                assert_eq!(name.raw(), "ck");
            }
            other => panic!("expected the moved removal first, got {other:?}"),
        }
        assert!(unaccounted(&cs, &found, &Partitions::default()).is_empty());
    }

    /// The check with nothing already on the target: every candidate stands.
    fn refusal_of(
        cs: &ChangeSet,
        dialect: &dyn crate::certified_fixture::FixtureEmission,
    ) -> Result<(), String> {
        later_relation_refusal(&names_a_later_relation(cs, dialect, None))
    }

    /// A candidate says where the target is asked: an unqualified name in
    /// `pg_catalog`, searched first; a qualified one nowhere, since its
    /// schema is the arrival's (#1589).
    #[test]
    fn a_later_name_is_looked_up_where_the_write_path_searches() {
        let searched = |default: &str| -> Vec<Vec<String>> {
            names_a_later_relation(
                &plan(vec![default_of("t", default), add_index("ix_new", None)]),
                &*pg(),
                None,
            )
            .into_iter()
            .map(|n| n.searched)
            .collect()
        };
        assert_eq!(searched("('ix_new'::regclass)::text"), [["pg_catalog"]]);
        assert_eq!(
            searched("('app.ix_new'::regclass)::text"),
            [Vec::<String>::new()]
        );
        assert!(searched("('other.ix_new'::regclass)::text").is_empty());
    }

    /// A routine's string body is analysed under its own `SET search_path`,
    /// an atomic body under the write path (measured on 16 and 18, #1599
    /// review). An unqualified name in the string body is looked up along
    /// the routine's path, up to the first schema it binds in: ahead of that
    /// schema the target answers, and a relation the plan makes earlier on
    /// the path binds it. A path the scan cannot read takes any schema.
    #[test]
    fn a_routine_body_reads_a_name_along_its_own_search_path() {
        let with_path = |name: &str, path: &str, body: &str| {
            Change::Module(ModuleChange::CreateModule {
                id: id(name),
                module: Box::new(module(
                    ModuleKind::Function,
                    &format!("() RETURNS integer LANGUAGE sql {path} AS $$ {body} $$"),
                )),
            })
        };
        let index_in = |schema: &str| {
            let mut ix = add_index("ix_new", None);
            if let Change::Index(IndexChange::AddIndex { table, .. }) = &mut ix {
                *table = TableName::new(schema, "u");
            }
            ix
        };
        let reads = "SELECT ('ix_new'::regclass)::oid::integer";
        let searched = |changes: Vec<Change>| -> Vec<(String, Vec<String>)> {
            names_a_later_relation(&plan(changes), &*pg(), None)
                .into_iter()
                .map(|n| (n.what, n.searched))
                .collect()
        };
        // In `app`, reading through `other`: an index made in `app` later
        // is not the one it names; one made in `other` later is.
        let own = "SET search_path = other, pg_temp";
        assert!(searched(vec![with_path("app.f()", own, reads), index_in("app")]).is_empty());
        let found = searched(vec![with_path("app.f()", own, reads), index_in("other")]);
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].0.contains("names other.ix_new"), "{found:?}");
        assert_eq!(found[0].1, ["pg_catalog"]);
        // In `other`, reading through `app`: the routine's schema is not
        // where the name is looked up (the adversarial case).
        let back = "SET search_path TO 'app', 'pg_temp'";
        let found = searched(vec![with_path("other.f()", back, reads), index_in("app")]);
        assert_eq!(found.len(), 1, "{found:?}");
        // Ahead of the schema it binds in, the target answers; a relation
        // the plan made earlier on the path binds it there.
        let two = "SET search_path = other, app";
        let found = searched(vec![with_path("app.f()", two, reads), index_in("app")]);
        assert_eq!(found[0].1, ["pg_catalog", "other"], "{found:?}");
        assert!(
            searched(vec![
                index_in("other"),
                with_path("app.f()", two, reads),
                index_in("app")
            ])
            .is_empty()
        );
        // A string body's literal is only checked as it is created: an
        // earlier schema on its path holding the name satisfies it though a
        // later relation of that name arrives first on the path, and the
        // target is asked about every schema the plan does not fill later.
        let first_app = "SET search_path = app, other, pg_temp";
        assert!(
            searched(vec![
                index_in("other"),
                with_path("app.f()", first_app, reads),
                index_in("app")
            ])
            .is_empty()
        );
        let found = searched(vec![
            with_path("app.f()", first_app, reads),
            index_in("app"),
        ]);
        assert_eq!(found[0].1, ["pg_catalog", "other"], "{found:?}");
        // Path entries named like a body's start are entries, and the body
        // after them is still read.
        for entries in ["begin, app", "return, app"] {
            let path = format!("SET search_path = {entries}");
            assert_eq!(
                searched(vec![with_path("app.f()", &path, reads), index_in("app")]).len(),
                1,
                "{entries}"
            );
        }
        // An unread clause hides where the header ends: every literal is
        // then read one level in, in any schema.
        let hidden = Change::Module(ModuleChange::CreateModule {
            id: id("app.h()"),
            module: Box::new(module(
                ModuleKind::Function,
                &format!(
                    "() RETURNS integer LANGUAGE sql SET search_path = $$x$$, return AS $$ {reads} $$"
                ),
            )),
        });
        assert_eq!(searched(vec![hidden, index_in("third")]).len(), 1);
        // An atomic body is parsed under the write path, whatever the
        // routine sets.
        let atomic = Change::Module(ModuleChange::CreateModule {
            id: id("app.g()"),
            module: Box::new(module(
                ModuleKind::Function,
                "() RETURNS integer LANGUAGE sql SET search_path = other \
                 RETURN ('ix_new'::regclass)::oid::integer",
            )),
        });
        assert_eq!(searched(vec![atomic, index_in("app")]).len(), 1);
        // A path the scan cannot read takes any schema.
        let current = "SET search_path FROM CURRENT";
        assert_eq!(
            searched(vec![
                with_path("app.f()", current, reads),
                index_in("third")
            ])
            .len(),
            1
        );
        // Negative: no path of its own is the write path.
        assert!(searched(vec![with_path("app.f()", "", reads), index_in("other")]).is_empty());
        // Negative: a literal holding quotes is data in a view and in an
        // atomic body; only a string body is read one level in.
        let data = |kind: ModuleKind, definition: &str| {
            Change::Module(ModuleChange::CreateModule {
                id: id("app.d()"),
                module: Box::new(module(kind, definition)),
            })
        };
        for (kind, definition) in [
            (ModuleKind::View, "SELECT '''app.ix_new'''::text AS s"),
            (
                ModuleKind::Function,
                "() RETURNS text LANGUAGE sql RETURN '''app.ix_new'''::text",
            ),
        ] {
            assert!(
                searched(vec![data(kind, definition), index_in("app")]).is_empty(),
                "{definition}"
            );
        }
        // The same quotes inside a string body are the literal it analyses.
        assert_eq!(
            searched(vec![
                data(
                    ModuleKind::Function,
                    "() RETURNS integer LANGUAGE sql AS 'SELECT (''app.ix_new''::regclass)::oid::integer'"
                ),
                index_in("app")
            ])
            .len(),
            1
        );
    }

    /// The routine's own path as its header spells it, in either form the
    /// engine accepts and `pg_get_functiondef` writes; a body's `SET` and an
    /// atomic body's statements are no clause, and a form the scan does not
    /// read says so rather than reading as no path.
    #[test]
    fn a_routine_path_is_read_from_the_header_alone() {
        let path = |definition: &str| routine_header(definition, &*pg()).path;
        let some = |schemas: &[&str]| Some(Some(schemas.iter().map(|s| (*s).to_owned()).collect()));
        assert_eq!(
            path("() RETURNS integer LANGUAGE sql AS $$ SELECT 1 $$"),
            Some(None)
        );
        assert_eq!(
            path(
                "() RETURNS integer LANGUAGE sql SET search_path = other, pg_temp AS $$ SELECT 1 $$"
            ),
            some(&["other", "pg_temp"])
        );
        assert_eq!(
            path(
                "() RETURNS integer LANGUAGE sql\n SET search_path TO 'other', 'pg_temp'\nAS $$ SELECT 1 $$"
            ),
            some(&["other", "pg_temp"])
        );
        // Each quoted argument is one schema, commas and all (measured on
        // 18); the last of two clauses is the one stored.
        assert_eq!(
            path("() RETURNS integer LANGUAGE sql SET search_path TO 'a,b' AS $$ SELECT 1 $$"),
            some(&["a,b"])
        );
        assert_eq!(
            path(
                "() RETURNS integer LANGUAGE sql SET search_path = app SET search_path = other AS $$ SELECT 1 $$"
            ),
            some(&["other"])
        );
        // A quoted setting name, and a parameter named like a body's start.
        assert_eq!(
            path("() RETURNS integer LANGUAGE sql SET \"search_path\" = other AS $$ SELECT 1 $$"),
            some(&["other"])
        );
        assert_eq!(
            path(
                "(begin integer) RETURNS TABLE (return integer) LANGUAGE sql SET search_path = other AS $$ SELECT 1 $$"
            ),
            some(&["other"])
        );
        assert_eq!(
            path(
                "() RETURNS integer LANGUAGE sql SET search_path = \"Other\", Third AS $$ SELECT 1 $$"
            ),
            some(&["Other", "third"])
        );
        // The engine's lexis (#1599 review): a setting's name in any case,
        // quoted or not; an unquoted non-ASCII letter kept as written, since
        // only ASCII folds; and a no-break space part of the name, since only
        // the scanner's six characters separate.
        assert_eq!(
            path("() RETURNS integer LANGUAGE sql SET \"SEARCH_PATH\" = other AS $$ SELECT 1 $$"),
            some(&["other"])
        );
        assert_eq!(
            path("() RETURNS integer LANGUAGE sql SET search_path = ÄPP AS $$ SELECT 1 $$"),
            some(&["Äpp"])
        );
        assert_eq!(
            path("() RETURNS integer LANGUAGE sql SET search_path = app\u{a0} AS $$ SELECT 1 $$"),
            some(&["app\u{a0}"])
        );
        // #1604: clauses are read forward, each value list to its end, so
        // schemas named `set` and `search_path` are list entries wherever
        // they stand, and a second clause after a quoted list still wins.
        for (clauses, schemas) in [
            (
                "SET search_path = other, set, search_path, app",
                &["other", "set", "search_path", "app"][..],
            ),
            (
                "SET search_path = set, search_path, other, pg_temp",
                &["set", "search_path", "other", "pg_temp"][..],
            ),
            (
                "SET search_path TO 'app', 'pg_temp' SET search_path TO 'other', 'pg_temp'",
                &["other", "pg_temp"][..],
            ),
        ] {
            assert_eq!(
                path(&format!(
                    "() RETURNS integer LANGUAGE sql {clauses} AS $$ SELECT 1 $$"
                )),
                some(schemas),
                "{clauses}"
            );
        }
        // Another setting's list is stepped over, quoted or bare.
        assert_eq!(
            path(
                "() RETURNS integer LANGUAGE sql SET work_mem = '64MB' SET statement_timeout = 0 SET search_path = other AS $$ SELECT 1 $$"
            ),
            some(&["other"])
        );
        // A clause after the string body still applies, and the body is
        // still the string after `AS`.
        let late = "() RETURNS integer AS $$ SELECT 1 $$ LANGUAGE sql SET search_path TO 'other', 'pg_temp'";
        assert_eq!(path(late), some(&["other", "pg_temp"]));
        assert_eq!(
            routine_header(late, &*pg()).body.as_deref(),
            Some(" SELECT 1 ")
        );
        // Not a clause: in the string body, or in an atomic body.
        assert_eq!(
            path("() RETURNS void LANGUAGE plpgsql AS $$ BEGIN SET search_path = x; END $$"),
            Some(None)
        );
        assert_eq!(
            path(
                "(\"begin\" integer) RETURNS void LANGUAGE sql SET search_path = x BEGIN ATOMIC UPDATE app.t SET search_path = 1; END"
            ),
            some(&["x"])
        );
        assert_eq!(
            path("() RETURNS void LANGUAGE sql BEGIN ATOMIC UPDATE app.t SET search_path = 1; END"),
            Some(None)
        );
        // Forms the scan does not read.
        for unread in [
            "SET search_path FROM CURRENT",
            "SET search_path TO DEFAULT",
            "SET search_path = \"$user\", public",
            "SET search_path = E'app'",
            "SET search_path /* c */ = app",
            // #1604: a dollar-quoted argument, and an unquoted `$user`.
            "SET search_path = $$other$$, app",
            "SET search_path = $user, app",
            // A comment inside the list: unread, never a shorter list.
            "SET search_path TO 'app' /* note */, 'other'",
        ] {
            assert_eq!(
                path(&format!(
                    "() RETURNS integer LANGUAGE sql {unread} AS $$ SELECT 1 $$"
                )),
                None,
                "{unread}"
            );
        }
    }

    /// #1576: PostgreSQL resolves `'app.ix'::regclass` when the expression is
    /// created, so a default set before the index it names fails the apply.
    /// The plan is refused with the two-plan remedy; set after the index, or
    /// naming anything the plan does not create later, it stands.
    #[test]
    fn an_expression_naming_a_relation_the_plan_creates_later_is_refused() {
        let named = "('app.ix_new'::regclass)::text";
        let refused = refusal_of(
            &plan(vec![default_of("t", named), add_index("ix_new", None)]),
            &*pg(),
        )
        .unwrap_err();
        assert!(
            refused.contains("app.t.n's default names app.ix_new"),
            "{refused}"
        );
        assert!(refused.contains("second plan"), "{refused}");
        // A check, and an index filter, are created the same way.
        let check = Change::Constraint(ConstraintChange::AddCheck {
            table: TableName::new("app", "t"),
            name: "ck".into(),
            constraint: CheckConstraint {
                expression: "'app.ix_new'::regclass IS NOT NULL".into(),
            },
        });
        assert!(refusal_of(&plan(vec![check, add_index("ix_new", None)]), &*pg()).is_err());
        // Negative: the index first, a name the plan does not create, a
        // literal that only contains the name, another schema, and a name in
        // a comment.
        for (default, created) in [
            (named, "ix_other"),
            ("'ix_new and more'", "ix_new"),
            ("('other.ix_new'::regclass)::text", "ix_new"),
            ("0 /* 'app.ix_new' */", "ix_new"),
            // An OID, and a non-ASCII letter the input does not fold.
            ("to_regclass('1259')::text", "1259"),
            ("to_regclass('app.ixÄ')::text", "ixä"),
        ] {
            assert_eq!(
                refusal_of(
                    &plan(vec![default_of("t", default), add_index(created, None)]),
                    &*pg()
                ),
                Ok(()),
                "{default} / {created}"
            );
        }
        assert_eq!(
            refusal_of(
                &plan(vec![add_index("ix_new", None), default_of("t", named)]),
                &*pg()
            ),
            Ok(())
        );
        // An unqualified name is read in the expression's own schema, the
        // whole write path: an index of that name elsewhere is no reference.
        let unqualified = "('ix_new'::regclass)::text";
        assert!(
            refusal_of(
                &plan(vec![
                    default_of("t", unqualified),
                    add_index("ix_new", None)
                ]),
                &*pg()
            )
            .is_err()
        );
        let mut elsewhere = add_index("ix_new", None);
        if let Change::Index(IndexChange::AddIndex { table, .. }) = &mut elsewhere {
            *table = TableName::new("other", "u");
        }
        assert_eq!(
            refusal_of(&plan(vec![default_of("t", unqualified), elsewhere]), &*pg()),
            Ok(())
        );
        // The same non-ASCII letter the plan creates is a reference.
        assert!(
            refusal_of(
                &plan(vec![
                    default_of("t", "to_regclass('app.ixÄ')::text"),
                    add_index("ixÄ", None)
                ]),
                &*pg()
            )
            .is_err()
        ); // A module's body, cast as the engine creates it, and a partition's
        // own default are read the same way (#1599 review); a module created
        // after the index stands.
        let reader = routine("app.f()", "SELECT ('app.ix_new'::regclass)::oid::integer");
        let refused = refusal_of(
            &plan(vec![reader.clone(), add_index("ix_new", None)]),
            &*pg(),
        )
        .unwrap_err();
        assert!(refused.contains("app.f() names app.ix_new"), "{refused}");
        assert_eq!(
            refusal_of(&plan(vec![add_index("ix_new", None), reader]), &*pg()),
            Ok(())
        );
        let atomic = Change::Module(ModuleChange::CreateModule {
            id: id("app.g()"),
            module: Box::new(module(
                ModuleKind::Function,
                "() RETURNS integer LANGUAGE sql RETURN ('app.ix_new'::regclass)::oid::integer",
            )),
        });
        assert!(refusal_of(&plan(vec![atomic, add_index("ix_new", None)]), &*pg()).is_err());
        let partition = Change::Table(TableChange::CreateTable {
            uid: Uid::derived(UidKind::Table, "app.p", 0),
            name: "app.p".parse().unwrap(),
            table: Box::new(Table {
                partition_of: Some(pbps_model::PartitionOf {
                    parent: "app.ev".parse().unwrap(),
                    bound: pbps_model::PartitionBound::Default,
                    columns: [(
                        "n".into(),
                        pbps_model::PartitionColumn {
                            default: Some(named.to_owned()),
                            not_null: false,
                        },
                    )]
                    .into(),
                }),
                ..Table::default()
            }),
            beside_default: None,
            moves_at_most: None,
        });
        let refused =
            refusal_of(&plan(vec![partition, add_index("ix_new", None)]), &*pg()).unwrap_err();
        assert!(refused.contains("app.p.n's own default"), "{refused}");
    }

    /// A new table `app.n` with an `id` column, a `label` column defaulting
    /// to `default`, a check `ck` and the named indexes with their filters.
    fn new_table(
        default: Option<&str>,
        check: Option<&str>,
        indexes: &[(&str, Option<&str>)],
    ) -> Table {
        let mut t = Table::default();
        t.columns.insert(
            "id".into(),
            Column::new("integer".parse().unwrap()).not_null(),
        );
        let mut label = Column::new("text".parse().unwrap());
        label.value_source = default.map_or(pbps_model::ValueSource::None, |text| {
            pbps_model::ValueSource::Default(text.into())
        });
        t.columns.insert("label".into(), label);
        if let Some(check) = check {
            t.checks.insert(
                "ck".into(),
                CheckConstraint {
                    expression: check.into(),
                },
            );
        }
        for (name, filter) in indexes {
            if let Change::Index(IndexChange::AddIndex { index, .. }) = add_index(name, *filter) {
                t.indexes.insert((*name).into(), *index);
            }
        }
        t
    }

    fn create(table: Table) -> Change {
        Change::Table(TableChange::CreateTable {
            uid: Uid::derived(UidKind::Table, "app.n", 0),
            name: TableName::new("app", "n"),
            table: Box::new(table),
            beside_default: None,
            moves_at_most: None,
        })
    }

    /// #1592: a new table's own indexes are created after its defaults and
    /// checks, its key's index included (measured on 18), and in name order.
    /// So one of its expressions naming one of them is refused, though both
    /// are one change; what is created before the expression is not.
    #[test]
    fn a_new_tables_own_indexes_arrive_after_its_expressions() {
        let names = |what: &str| format!("('app.{what}'::regclass)::text");
        // Its default, naming its index, its unique constraint's and its
        // named primary key's.
        for own in ["ix_new", "uq_n", "pk_n"] {
            let mut t = new_table(Some(&names(own)), None, &[("ix_new", None)]);
            t.unique.insert(
                "uq_n".into(),
                pbps_model::UniqueConstraint {
                    columns: vec!["id".into()],
                    storage_parameters: Default::default(),
                    filegroup: None,
                },
            );
            t.primary_key = Some(pbps_model::PrimaryKey {
                name: Some("pk_n".into()),
                columns: vec!["id".into()],
                storage_parameters: Default::default(),
                filegroup: None,
            });
            let refused = refusal_of(&plan(vec![create(t)]), &*pg()).unwrap_err();
            assert!(
                refused.contains(&format!(
                    "app.n.label's default or expression names app.{own}"
                )),
                "{refused}"
            );
        }
        // Its check, naming its index.
        let check = format!("{} <> ''", names("ix_new"));
        assert!(
            refusal_of(
                &plan(vec![create(new_table(
                    None,
                    Some(&check),
                    &[("ix_new", None)]
                ))]),
                &*pg()
            )
            .is_err()
        );
        // An index filter naming a sibling created after it, in name order.
        let filter = format!("{} IS NOT NULL", names("ix_b"));
        assert!(
            refusal_of(
                &plan(vec![create(new_table(
                    None,
                    None,
                    &[("ix_a", Some(&filter)), ("ix_b", None)]
                ))]),
                &*pg()
            )
            .is_err()
        );
        // Negative: the table itself from its default, its key's index from
        // its check (added after the key), a sibling created before the
        // index naming it, and a relation the plan does not create, such as
        // an existing table's index.
        let mut keyed = new_table(None, Some(&format!("{} <> ''", names("pk_n"))), &[]);
        keyed.primary_key = Some(pbps_model::PrimaryKey {
            name: Some("pk_n".into()),
            columns: vec!["id".into()],
            storage_parameters: Default::default(),
            filegroup: None,
        });
        let before = format!("{} IS NOT NULL", names("ix_a"));
        for cs in [
            plan(vec![create(new_table(Some(&names("n")), None, &[]))]),
            plan(vec![create(keyed)]),
            plan(vec![create(new_table(
                None,
                None,
                &[("ix_a", None), ("ix_b", Some(&before))],
            ))]),
            plan(vec![create(new_table(
                Some(&names("ix_elsewhere")),
                None,
                &[("ix_new", None)],
            ))]),
        ] {
            assert_eq!(refusal_of(&cs, &*pg()), Ok(()), "{cs:?}");
        }
    }

    /// #1619: an unnamed key's index arrives under the name the engine
    /// generates, `<table>_pkey` cut to fit 63 bytes (measured on 18). A new
    /// table's default naming it is refused, as is an earlier default naming
    /// the index a key set on an existing table brings. The target is asked
    /// about the name in its own schema, where a relation holding it now
    /// makes the engine number the key's index instead.
    #[test]
    fn an_unnamed_keys_generated_index_name_arrives_with_the_key() {
        let names = |what: &str| format!("('app.{what}'::regclass)::text");
        let unnamed = || pbps_model::PrimaryKey {
            name: None,
            columns: vec!["id".into()],
            storage_parameters: Default::default(),
            filegroup: None,
        };
        let keyed = |default: &str| {
            let mut t = new_table(Some(default), None, &[]);
            t.primary_key = Some(unnamed());
            t
        };
        let later =
            names_a_later_relation(&plan(vec![create(keyed(&names("n_pkey")))]), &*pg(), None);
        assert_eq!(later.len(), 1, "{later:?}");
        assert!(later[0].what.contains("names app.n_pkey"), "{later:?}");
        assert_eq!(later[0].searched, ["app"]);
        // A key set on an existing table, after a default naming its index.
        let set = Change::Constraint(ConstraintChange::SetPrimaryKey {
            table: TableName::new("app", "t"),
            from: None,
            to: Some(unnamed()),
            nonclustered: false,
        });
        let later = names_a_later_relation(
            &plan(vec![default_of("t", &names("t_pkey")), set]),
            &*pg(),
            None,
        );
        assert_eq!(later.len(), 1, "{later:?}");
        assert_eq!(later[0].searched, ["app"]);
        // The table's part is cut to fit, when it is ASCII up to the cut.
        assert_eq!(key_candidate("n", 0).as_deref(), Some("n_pkey"));
        assert_eq!(
            key_candidate(&"t".repeat(63), 0),
            Some(format!("{}_pkey", "t".repeat(58)))
        );
        assert_eq!(
            key_candidate(&"u".repeat(58), 0),
            Some(format!("{}_pkey", "u".repeat(58)))
        );
        // Negative: past the cut with other characters inside it, the name
        // depends on the database's encoding and is not told, even where a
        // UTF-8 cut would drop the wider character: one byte in LATIN1, it
        // is kept there (#1729 review).
        assert_eq!(key_candidate(&"ä".repeat(31), 0), None);
        let tail = format!("{}é", "a".repeat(57));
        assert_eq!(key_candidate(&tail, 0), None);
        assert_eq!(
            key_candidate(&tail, 1),
            Some(format!("{}_pkey1", "a".repeat(57)))
        );
        // Negative: a named key's index is its name, not the generated one;
        // a name the plan also declares is the declared relation's, and the
        // key's index is numbered; another table's key is another name.
        let mut named = keyed(&names("n_pkey"));
        named.primary_key.as_mut().unwrap().name = Some("pk_n".into());
        for cs in [
            plan(vec![create(named)]),
            plan(vec![create(keyed(&names("m_pkey")))]),
        ] {
            assert_eq!(refusal_of(&cs, &*pg()), Ok(()), "{cs:?}");
        }
        // A string body checked against its own path, where two schemas get
        // the generated name later: either may hold it now, so the target is
        // asked about both (#1640 review).
        let body = Change::Module(ModuleChange::CreateModule {
            id: id("app.f()"),
            module: Box::new(module(
                ModuleKind::Function,
                "() RETURNS integer LANGUAGE sql SET search_path = app, other \
                 AS $$ SELECT ('n_pkey'::regclass)::oid::integer $$",
            )),
        });
        let key_on = |schema: &str| {
            Change::Constraint(ConstraintChange::SetPrimaryKey {
                table: TableName::new(schema, "n"),
                from: None,
                to: Some(unnamed()),
                nonclustered: false,
            })
        };
        let later = names_a_later_relation(
            &plan(vec![body, key_on("app"), key_on("other")]),
            &*pg(),
            None,
        );
        assert_eq!(later.len(), 1, "{later:?}");
        assert_eq!(later[0].searched, ["pg_catalog", "app", "other"]);
        // Two tables cutting to one generated name: the first key holds it,
        // so the first table's check naming it binds that index, and the
        // second key's index is numbered.
        let long = |last: char| format!("{}{last}", "t".repeat(62));
        let pair = |table: &str, check: Option<&str>| {
            let mut t = new_table(None, check, &[]);
            t.primary_key = Some(unnamed());
            Change::Table(TableChange::CreateTable {
                uid: Uid::derived(UidKind::Table, &format!("app.{table}"), 0),
                name: TableName::new("app", table),
                table: Box::new(t),
                beside_default: None,
                moves_at_most: None,
            })
        };
        let cut = format!("{}_pkey", "t".repeat(58));
        let check = format!("{} <> ''", names(&cut));
        assert_eq!(
            refusal_of(
                &plan(vec![pair(&long('a'), Some(&check)), pair(&long('b'), None)]),
                &*pg()
            ),
            Ok(())
        );
        // Held by an index the plan declares: that index is the arrival,
        // and its name is its own, so the target is not asked.
        let mut held = new_table(Some(&names("n_pkey")), None, &[("n_pkey", None)]);
        held.primary_key = Some(unnamed());
        let later = names_a_later_relation(&plan(vec![create(held)]), &*pg(), None);
        assert_eq!(later.len(), 1, "{later:?}");
        assert!(later[0].searched.is_empty(), "{later:?}");
    }

    #[test]
    fn constraint_trigger_clone_holders_follow_their_parent_and_partition_lifetimes() {
        let parent: TableName = "app.p".parse().unwrap();
        let child: TableName = "parts.p1".parse().unwrap();
        let id: ModuleId = "app.p.n_pkey".parse().unwrap();
        let module = |constraint| {
            Box::new(pbps_model::Module {
                kind: ModuleKind::Trigger,
                description: None,
                definition: format!(
                    "{}AFTER INSERT ON app.p FOR EACH ROW EXECUTE FUNCTION app.f()",
                    if constraint { "CONSTRAINT " } else { "" }
                ),
                options: Default::default(),
            })
        };
        let mut baseline = Schema::default();
        baseline.modules.insert(id.clone(), *module(true));
        baseline.tables.insert(parent.clone(), Default::default());
        baseline.tables.insert(
            child.clone(),
            pbps_model::Table {
                partition_of: Some(pbps_model::PartitionOf {
                    parent: parent.clone(),
                    bound: pbps_model::PartitionBound::Range {
                        from: vec![pbps_model::BoundDatum::Value("0".into())],
                        to: vec![pbps_model::BoundDatum::Value("10".into())],
                    },
                    columns: Default::default(),
                }),
                ..Default::default()
            },
        );
        let holder = KeyNameHolder {
            name: "parts.n_pkey".parse().unwrap(),
            owner: Some(child.clone()),
            primary_key: false,
            constraint: true,
            trigger: Some("n_pkey".into()),
            clones_to_partitions: false,
            parent_trigger: Some(id.clone()),
        };
        let drop = |id: ModuleId| {
            Change::Module(ModuleChange::DropModule {
                id,
                kind: ModuleKind::Trigger,
            })
        };
        let create = |constraint| {
            Change::Module(ModuleChange::CreateModule {
                id: id.clone(),
                module: module(constraint),
            })
        };
        let attach = Change::Partition(PartitionChange::AttachPartition {
            uid: Uid::derived(UidKind::Table, "parts.p2", 0),
            table: "parts.p2".parse().unwrap(),
            parent: parent.clone(),
            bound: pbps_model::PartitionBound::Range {
                from: vec![pbps_model::BoundDatum::Value("10".into())],
                to: vec![pbps_model::BoundDatum::Value("20".into())],
            },
            key: vec![],
            shape: Box::default(),
            rehearsal: None,
        });
        let key = Change::Constraint(ConstraintChange::SetPrimaryKey {
            table: "parts.n".parse().unwrap(),
            from: None,
            nonclustered: false,
            to: Some(pbps_model::PrimaryKey {
                name: None,
                columns: vec!["id".into()],
                storage_parameters: Default::default(),
                filegroup: None,
            }),
        });
        let arrival = |mut prefix: Vec<Change>, holders: &[KeyNameHolder], baseline: &Schema| {
            let at = prefix.len();
            prefix.push(key.clone());
            let cs = plan(prefix);
            key_arrivals(
                &cs,
                &*pg(),
                vec![((at, AT_CREATE + 1), "parts.n".parse().unwrap())],
                &[],
                Some(holders),
                baseline,
            )
            .0[0]
                .1
                .clone()
        };
        let row = std::slice::from_ref(&holder);
        assert_eq!(arrival(vec![], row, &baseline).name, "n_pkey1");
        assert_eq!(
            arrival(vec![drop(id.clone())], row, &baseline).name,
            "n_pkey"
        );
        assert_eq!(
            arrival(
                vec![drop("app.other.n_pkey".parse().unwrap())],
                row,
                &baseline
            )
            .name,
            "n_pkey1"
        );
        assert_eq!(
            arrival(vec![drop(id.clone()), create(false)], row, &baseline).name,
            "n_pkey"
        );
        assert_eq!(
            arrival(vec![drop(id.clone()), create(true)], row, &baseline).name,
            "n_pkey1"
        );
        assert_eq!(
            arrival(vec![attach.clone()], &[], &baseline).name,
            "n_pkey1"
        );
        assert_eq!(
            arrival(vec![drop(id.clone()), attach.clone()], &[], &baseline).name,
            "n_pkey"
        );
        assert_eq!(
            arrival(
                vec![
                    attach.clone(),
                    Change::Partition(PartitionChange::DetachPartition {
                        uid: Uid::derived(UidKind::Table, "parts.p2", 0),
                        table: "parts.p2".parse().unwrap(),
                        parent: parent.clone(),
                        names: vec![],
                        shape: Box::default(),
                    })
                ],
                &[],
                &baseline
            )
            .name,
            "n_pkey"
        );
        let new_partition = Change::Table(TableChange::CreateTable {
            uid: Uid::derived(UidKind::Table, "parts.p2", 0),
            name: "parts.p2".parse().unwrap(),
            table: Box::new(pbps_model::Table {
                partition_of: Some(pbps_model::PartitionOf {
                    parent: parent.clone(),
                    bound: pbps_model::PartitionBound::Range {
                        from: vec![pbps_model::BoundDatum::Value("10".into())],
                        to: vec![pbps_model::BoundDatum::Value("20".into())],
                    },
                    columns: Default::default(),
                }),
                ..Default::default()
            }),
            beside_default: None,
            moves_at_most: None,
        });
        assert_eq!(arrival(vec![new_partition], &[], &baseline).name, "n_pkey1");
        let mut without_trigger = baseline.clone();
        without_trigger.modules.clear();
        assert_eq!(
            arrival(vec![create(true)], &[], &without_trigger).name,
            "n_pkey1"
        );
        assert_eq!(
            arrival(
                vec![Change::Module(ModuleChange::AlterModule {
                    id: id.clone(),
                    module: module(false)
                })],
                row,
                &baseline
            )
            .name,
            "n_pkey"
        );
        let mut ordinary = baseline.clone();
        ordinary.modules.insert(id.clone(), *module(false));
        assert_eq!(arrival(vec![attach], &[], &ordinary).name, "n_pkey");
        let moved: TableName = "moved.p".parse().unwrap();
        assert_eq!(
            arrival(
                vec![
                    Change::Table(TableChange::RenameTable {
                        uid: Uid::derived(UidKind::Table, "app.p", 0),
                        from: parent,
                        to: moved.clone(),
                        defaults: vec![],
                    }),
                    drop(ModuleId::Trigger {
                        on: moved,
                        name: "n_pkey".into()
                    })
                ],
                row,
                &baseline
            )
            .name,
            "n_pkey"
        );
    }

    #[test]
    fn catalog_constraint_trigger_producers_follow_partition_and_parent_changes() {
        let parent: TableName = "app.p".parse().unwrap();
        let child: TableName = "parts.p1".parse().unwrap();
        let moved: TableName = "moved.p".parse().unwrap();
        let id = ModuleId::Trigger {
            on: parent.clone(),
            name: "n_pkey".into(),
        };
        // A trigger rename leaves its companion under an unrelated name.
        // New clones take the trigger's current name, in their own schema.
        let holder = KeyNameHolder {
            name: "app.old_name".parse().unwrap(),
            owner: Some(parent.clone()),
            primary_key: false,
            constraint: true,
            trigger: Some("n_pkey".into()),
            parent_trigger: None,
            clones_to_partitions: true,
        };
        let bound = pbps_model::PartitionBound::Range {
            from: vec![pbps_model::BoundDatum::Value("0".into())],
            to: vec![pbps_model::BoundDatum::Value("10".into())],
        };
        let attach = |parent: &TableName| {
            Change::Partition(PartitionChange::AttachPartition {
                uid: Uid::derived(UidKind::Table, "parts.p1", 0),
                table: child.clone(),
                parent: parent.clone(),
                bound: bound.clone(),
                key: vec![],
                shape: Box::default(),
                rehearsal: None,
            })
        };
        let create = Change::Table(TableChange::CreateTable {
            uid: Uid::derived(UidKind::Table, "parts.p1", 0),
            name: child.clone(),
            table: Box::new(pbps_model::Table {
                partition_of: Some(pbps_model::PartitionOf {
                    parent: parent.clone(),
                    bound: bound.clone(),
                    columns: Default::default(),
                }),
                ..Default::default()
            }),
            beside_default: None,
            moves_at_most: None,
        });
        let arrival =
            |mut changes: Vec<Change>, holders: Option<&[KeyNameHolder]>, baseline: &Schema| {
                let at = changes.len();
                changes.push(Change::Constraint(ConstraintChange::SetPrimaryKey {
                    table: "parts.n".parse().unwrap(),
                    from: None,
                    to: Some(pbps_model::PrimaryKey {
                        name: None,
                        columns: vec!["id".into()],
                        storage_parameters: Default::default(),
                        filegroup: None,
                    }),
                    nonclustered: false,
                }));
                key_arrivals(
                    &plan(changes),
                    &*pg(),
                    vec![((at, AT_CREATE + 1), "parts.n".parse().unwrap())],
                    &[],
                    holders,
                    baseline,
                )
                .0[0]
                    .1
                    .name
                    .clone()
            };
        let row = Some(std::slice::from_ref(&holder));
        let baseline = Schema::default();
        for change in [attach(&parent), create] {
            assert_eq!(arrival(vec![change], row, &baseline), "n_pkey1");
        }
        assert_eq!(arrival(vec![], row, &baseline), "n_pkey");
        assert_eq!(arrival(vec![attach(&moved)], row, &baseline), "n_pkey");
        assert_eq!(arrival(vec![attach(&parent)], None, &baseline), "n_pkey");
        assert_eq!(
            arrival(vec![attach(&parent)], Some(&[]), &baseline),
            "n_pkey"
        );
        let mut noncloning = holder.clone();
        noncloning.clones_to_partitions = false;
        assert_eq!(
            arrival(vec![attach(&parent)], Some(&[noncloning]), &baseline),
            "n_pkey"
        );
        let rename = Change::Table(TableChange::RenameTable {
            uid: Uid::derived(UidKind::Table, "app.p", 0),
            from: parent.clone(),
            to: moved.clone(),
            defaults: vec![],
        });
        assert_eq!(
            arrival(vec![rename.clone(), attach(&moved)], row, &baseline),
            "n_pkey1"
        );
        let drop = |name: &TableName| {
            Change::Table(TableChange::DropTable {
                uid: Uid::derived(UidKind::Table, &name.raw().to_string(), 0),
                name: name.clone(),
                detach_from: None,
            })
        };
        for changes in [
            vec![drop(&parent), attach(&parent)],
            vec![attach(&parent), drop(&parent)],
            vec![rename, drop(&moved), attach(&moved)],
            vec![attach(&parent), drop(&child)],
            vec![
                attach(&parent),
                Change::Partition(PartitionChange::DetachPartition {
                    uid: Uid::derived(UidKind::Table, "parts.p1", 0),
                    table: child.clone(),
                    parent: parent.clone(),
                    names: vec![],
                    shape: Box::default(),
                }),
            ],
        ] {
            assert_eq!(arrival(changes, row, &baseline), "n_pkey");
        }
        let ordinary = pbps_model::Module {
            kind: ModuleKind::Trigger,
            description: None,
            definition: "AFTER INSERT ON app.p FOR EACH ROW EXECUTE FUNCTION app.f()".into(),
            options: Default::default(),
        };
        let mut declared = baseline.clone();
        declared.modules.insert(id.clone(), ordinary.clone());
        assert_eq!(arrival(vec![attach(&parent)], row, &declared), "n_pkey");
        assert_eq!(
            arrival(
                vec![
                    Change::Module(ModuleChange::AlterModule {
                        id,
                        module: Box::new(ordinary)
                    }),
                    attach(&parent)
                ],
                row,
                &baseline
            ),
            "n_pkey"
        );
    }

    /// #1738: a constraint trigger's `pg_constraint` row holds its name like
    /// any constraint, and `DROP TRIGGER` frees it (measured on 16 and 18).
    /// Dropped first, the key takes `n_pkey`, so a default naming it is
    /// refused. Negatives: kept, it numbers the key, so `n_pkey1` is refused
    /// instead; dropped and created again before the key, it holds the name
    /// again; an ordinary trigger created in its place holds nothing; a
    /// trigger of that name on another table is another one; and a row whose
    /// trigger was renamed to `kept` goes with `kept`, not with a trigger
    /// that took the row's name since (#1752 review).
    #[test]
    fn a_constraint_triggers_name_goes_with_the_trigger() {
        let names = |what: &str| format!("('app.{what}'::regclass)::text");
        let keyed_as = |default: &str| {
            let mut t = new_table(Some(default), None, &[]);
            t.primary_key = Some(pbps_model::PrimaryKey {
                name: None,
                columns: vec!["id".into()],
                storage_parameters: Default::default(),
                filegroup: None,
            });
            Change::Table(TableChange::CreateTable {
                uid: Uid::derived(UidKind::Table, "app.n", 0),
                name: TableName::new("app", "n"),
                table: Box::new(t),
                beside_default: None,
                moves_at_most: None,
            })
        };
        let row_of = |trigger: &str| {
            [KeyNameHolder {
                name: TableName::new("app", "n_pkey"),
                owner: Some(TableName::new("app", "t")),
                primary_key: false,
                constraint: true,
                trigger: Some(trigger.into()),
                clones_to_partitions: false,
                parent_trigger: None,
            }]
        };
        let row = row_of("n_pkey");
        let on = |table: &str| ModuleId::Trigger {
            on: TableName::new("app", table),
            name: "n_pkey".into(),
        };
        let drop_named = |table: &str, name: &str| {
            Change::Module(ModuleChange::DropModule {
                id: ModuleId::Trigger {
                    on: TableName::new("app", table),
                    name: name.into(),
                },
                kind: ModuleKind::Trigger,
            })
        };
        let drop = |table: &str| drop_named(table, "n_pkey");
        let create = |marker: &str| {
            Change::Module(ModuleChange::CreateModule {
                id: on("t"),
                module: Box::new(pbps_model::Module {
                    kind: ModuleKind::Trigger,
                    description: None,
                    definition: format!(
                        "{marker}AFTER INSERT ON app.t FOR EACH ROW EXECUTE FUNCTION app.f()"
                    ),
                    options: Default::default(),
                }),
            })
        };
        let refused_over = |changes: Vec<Change>, holders: &[KeyNameHolder]| -> Vec<String> {
            names_a_later_relation(&plan(changes), &*pg(), Some(holders))
                .into_iter()
                .map(|n| n.what)
                .collect()
        };
        let refused = |changes: Vec<Change>| refused_over(changes, &row);

        let found = refused(vec![drop("t"), keyed_as(&names("n_pkey"))]);
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].contains("names app.n_pkey"), "{found:?}");

        assert_eq!(refused(vec![keyed_as(&names("n_pkey1"))]).len(), 1);
        assert!(refused(vec![keyed_as(&names("n_pkey"))]).is_empty());
        let rebuilt = refused(vec![
            drop("t"),
            create("CONSTRAINT "),
            keyed_as(&names("n_pkey1")),
        ]);
        assert_eq!(rebuilt.len(), 1, "{rebuilt:?}");
        let ordinary = refused(vec![drop("t"), create(""), keyed_as(&names("n_pkey"))]);
        assert_eq!(ordinary.len(), 1, "{ordinary:?}");
        assert!(refused(vec![drop("u"), keyed_as(&names("n_pkey"))]).is_empty());
        let renamed = row_of("kept");
        assert!(
            refused_over(vec![drop("t"), keyed_as(&names("n_pkey"))], &renamed).is_empty(),
            "the dropped `n_pkey` is an ordinary trigger, and the row stays `kept`'s"
        );
        assert_eq!(
            refused_over(
                vec![drop_named("t", "kept"), keyed_as(&names("n_pkey"))],
                &renamed
            )
            .len(),
            1
        );
    }

    /// #1645: with what holds the candidates on the target now, an unnamed
    /// key's index arrives under the name the engine will choose: the first
    /// of `_pkey`, `_pkey1`… that no holder kept to that point, no earlier
    /// arrival and no earlier key holds (measured on 16 and 18). A literal
    /// naming that index is then refused, a qualified one without asking the
    /// target, and one naming a candidate that stays held is not.
    #[test]
    fn a_key_takes_the_first_candidate_free_when_it_is_created() {
        let names = |what: &str| format!("('app.{what}'::regclass)::text");
        let unnamed = || pbps_model::PrimaryKey {
            name: None,
            columns: vec!["id".into()],
            storage_parameters: Default::default(),
            filegroup: None,
        };
        let keyed_as = |table: &str, default: &str| {
            let mut t = new_table(Some(default), None, &[]);
            t.primary_key = Some(unnamed());
            Change::Table(TableChange::CreateTable {
                uid: Uid::derived(UidKind::Table, &format!("app.{table}"), 0),
                name: TableName::new("app", table),
                table: Box::new(t),
                beside_default: None,
                moves_at_most: None,
            })
        };
        let holder = |name: &str, owner: Option<&str>, primary_key: bool| KeyNameHolder {
            name: TableName::new("app", name),
            owner: owner.map(|o| TableName::new("app", o)),
            primary_key,
            constraint: false,
            trigger: None,
            clones_to_partitions: false,
            parent_trigger: None,
        };
        // What the planner refuses, with the target asked about nothing:
        // each name told is qualified here, so none is asked.
        let refused = |changes: Vec<Change>, holders: &[KeyNameHolder]| -> Vec<String> {
            names_a_later_relation(&plan(changes), &*pg(), Some(holders))
                .into_iter()
                .inspect(|n| assert!(n.searched.is_empty(), "{n:?}"))
                .map(|n| n.what)
                .collect()
        };
        let drop_table = |name: &str| {
            Change::Table(TableChange::DropTable {
                uid: Uid::derived(UidKind::Table, &format!("app.{name}"), 0),
                name: TableName::new("app", name),
                detach_from: None,
            })
        };
        let key_of_t = |from: bool| {
            Change::Constraint(ConstraintChange::SetPrimaryKey {
                table: TableName::new("app", "t"),
                from: from.then(unnamed),
                to: (!from).then(unnamed),
                nonclustered: false,
            })
        };

        // Two tables cutting to one name: the second key's index is the
        // numbered one, cut again, and a default naming it is refused.
        let long = |last: char| format!("{}{last}", "t".repeat(62));
        let numbered = format!("{}_pkey1", "t".repeat(57));
        let found = refused(
            vec![
                keyed_as(&long('a'), "''"),
                keyed_as(&long('b'), &names(&numbered)),
            ],
            &[],
        );
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].contains(&numbered), "{found:?}");
        // A table holding `n_pkey` dropped first frees the name, so the key
        // takes it, after the default naming it.
        let found = refused(
            vec![drop_table("n_pkey"), keyed_as("n", &names("n_pkey"))],
            &[holder("n_pkey", None, false)],
        );
        assert_eq!(found.len(), 1, "{found:?}");
        // An unnamed key replaced: its index's name is free once the old key
        // is dropped, so a default set in between names the new key's index
        // before it exists (the third instance on #1645).
        let found = refused(
            vec![
                key_of_t(true),
                default_of("t", &names("t_pkey")),
                key_of_t(false),
            ],
            &[holder("t_pkey", Some("t"), true)],
        );
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].contains("names app.t_pkey"), "{found:?}");

        // Negative: a holder kept numbers the key, so the name stays the
        // holder's, which the default binds; the same with an index of
        // another table, a holder whose table the plan drops is another, or
        // a holder dropped only after the key. A check the plan adds earlier
        // numbers the key too.
        let check = Change::Constraint(ConstraintChange::AddCheck {
            table: TableName::new("app", "t"),
            name: "n_pkey".into(),
            constraint: CheckConstraint {
                expression: "id > 0".into(),
            },
        });
        for (changes, holders) in [
            (
                vec![keyed_as("n", &names("n_pkey"))],
                vec![holder("n_pkey", None, false)],
            ),
            (
                vec![keyed_as("n", &names("n_pkey"))],
                vec![holder("n_pkey", Some("t"), false)],
            ),
            (
                vec![drop_table("x"), keyed_as("n", &names("n_pkey"))],
                vec![holder("n_pkey", Some("t"), false)],
            ),
            (
                vec![keyed_as("n", &names("n_pkey")), drop_table("n_pkey")],
                vec![holder("n_pkey", None, false)],
            ),
            (vec![check.clone(), keyed_as("n", "''")], Vec::new()),
        ] {
            assert_eq!(
                refused(changes.clone(), &holders),
                Vec::<String>::new(),
                "{changes:?}"
            );
        }
        // ... and the numbered name is where the key's index arrives, as
        // with a check of that name on the target now.
        let found = refused(vec![check, keyed_as("n", &names("n_pkey1"))], &[]);
        assert_eq!(found.len(), 1, "{found:?}");
        let checked = KeyNameHolder {
            constraint: true,
            ..holder("n_pkey", Some("t"), false)
        };
        let found = refused(
            vec![keyed_as("n", &names("n_pkey1"))],
            std::slice::from_ref(&checked),
        );
        assert_eq!(found.len(), 1, "{found:?}");
        // A check and an index of one name on one table are two holders:
        // dropping the check leaves the index, which numbers the key
        // (measured on 16 and 18, #1729 review).
        let drop_check = Change::Constraint(ConstraintChange::DropCheck {
            table: TableName::new("app", "t"),
            name: "n_pkey".into(),
        });
        let both = [checked, holder("n_pkey", Some("t"), false)];
        assert_eq!(
            refused(
                vec![drop_check.clone(), keyed_as("n", &names("n_pkey"))],
                &both
            ),
            Vec::<String>::new()
        );
        assert_eq!(
            refused(vec![drop_check, keyed_as("n", &names("n_pkey1"))], &both).len(),
            1
        );
        // Negative: a name the plan declares earlier is that relation's,
        // and the key's index is numbered past it.
        assert_eq!(
            refused(
                vec![add_index("n_pkey", None), keyed_as("n", &names("n_pkey"))],
                &[]
            ),
            Vec::<String>::new()
        );
        // Offline, the same replaced key is asked of the target, which
        // still holds the old key's index and so answers it: what #1645
        // fixes with the holders.
        let later = names_a_later_relation(
            &plan(vec![
                key_of_t(true),
                default_of("t", &names("t_pkey")),
                key_of_t(false),
            ]),
            &*pg(),
            None,
        );
        assert_eq!(later[0].searched, ["app"], "{later:?}");
    }

    /// #1729 review: a rename moves a table and what it owns. A table dropped
    /// under a name another table is then renamed to frees only its own
    /// names; one moved into the key's schema brings its index there, which
    /// numbers the key past it. A default naming either index binds the one
    /// that is there, and is not refused.
    #[test]
    fn a_rename_moves_the_names_a_table_holds() {
        let names = |what: &str| format!("('app.{what}'::regclass)::text");
        let unnamed = || pbps_model::PrimaryKey {
            name: None,
            columns: vec!["id".into()],
            storage_parameters: Default::default(),
            filegroup: None,
        };
        let keyed_as = |table: &str, default: &str| {
            let mut t = new_table(Some(default), None, &[]);
            t.primary_key = Some(unnamed());
            Change::Table(TableChange::CreateTable {
                uid: Uid::derived(UidKind::Table, &format!("app.{table}"), 0),
                name: TableName::new("app", table),
                table: Box::new(t),
                beside_default: None,
                moves_at_most: None,
            })
        };
        let rename = |from: TableName, to: TableName| {
            Change::Table(TableChange::RenameTable {
                uid: Uid::derived(UidKind::Table, &from.raw().to_string(), 0),
                from,
                to,
                defaults: Vec::new(),
            })
        };
        let refused = |changes: Vec<Change>, holders: &[KeyNameHolder]| -> Vec<String> {
            names_a_later_relation(&plan(changes), &*pg(), Some(holders))
                .into_iter()
                .map(|n| n.what)
                .collect()
        };
        // `app.target` dropped, `app.old` renamed to it, and `app.old`
        // created again: `old_pkey` stays with the renamed table.
        let drop_target = Change::Table(TableChange::DropTable {
            uid: Uid::derived(UidKind::Table, "app.target", 0),
            name: TableName::new("app", "target"),
            detach_from: None,
        });
        let swapped = |default: &str| {
            vec![
                drop_target.clone(),
                rename(
                    TableName::new("app", "old"),
                    TableName::new("app", "target"),
                ),
                keyed_as("old", &names(default)),
            ]
        };
        let old_key = [KeyNameHolder {
            name: TableName::new("app", "old_pkey"),
            owner: Some(TableName::new("app", "old")),
            primary_key: true,
            constraint: false,
            trigger: None,
            clones_to_partitions: false,
            parent_trigger: None,
        }];
        assert_eq!(refused(swapped("old_pkey"), &old_key), Vec::<String>::new());
        assert_eq!(refused(swapped("old_pkey1"), &old_key).len(), 1);
        // `archive.t` moved into `app` with its index `n_pkey1`, while
        // `app.n_pkey` is held: the key's index is `n_pkey2`.
        let moved = |default: &str| {
            vec![
                rename(TableName::new("archive", "t"), TableName::new("app", "t")),
                keyed_as("n", &names(default)),
            ]
        };
        let held = [
            KeyNameHolder {
                name: TableName::new("app", "n_pkey"),
                owner: None,
                primary_key: false,
                constraint: false,
                trigger: None,
                clones_to_partitions: false,
                parent_trigger: None,
            },
            KeyNameHolder {
                name: TableName::new("archive", "n_pkey1"),
                owner: Some(TableName::new("archive", "t")),
                primary_key: false,
                constraint: false,
                trigger: None,
                clones_to_partitions: false,
                parent_trigger: None,
            },
        ];
        assert_eq!(refused(moved("n_pkey1"), &held), Vec::<String>::new());
        assert_eq!(refused(moved("n_pkey2"), &held).len(), 1);
        assert!(
            key_name_prefixes(&plan(moved("n_pkey1")))
                .contains(&("archive".to_owned(), "n_pkey".to_owned()))
        );
        // Moved in and then dropped, the index frees its name there.
        let dropped = vec![
            rename(TableName::new("archive", "t"), TableName::new("app", "t")),
            Change::Index(IndexChange::DropIndex {
                table: TableName::new("app", "t"),
                name: "n_pkey1".into(),
            }),
            keyed_as("n", &names("n_pkey1")),
        ];
        assert_eq!(refused(dropped, &held).len(), 1);
        // Dropped before the index moves in, a name is free only until it
        // does: the moved index holds `n_pkey` then.
        let refill = |default: &str| {
            vec![
                Change::Table(TableChange::DropTable {
                    uid: Uid::derived(UidKind::Table, "app.n_pkey", 0),
                    name: TableName::new("app", "n_pkey"),
                    detach_from: None,
                }),
                rename(TableName::new("archive", "t"), TableName::new("app", "t")),
                keyed_as("n", &names(default)),
            ]
        };
        let refilled = [
            held[0].clone(),
            KeyNameHolder {
                name: TableName::new("archive", "n_pkey"),
                ..held[1].clone()
            },
        ];
        assert_eq!(refused(refill("n_pkey"), &refilled), Vec::<String>::new());
        assert_eq!(refused(refill("n_pkey1"), &refilled).len(), 1);
        // A drop names its table as it is where the drop runs: `s2.b`'s
        // index dropped before `s2.b` moves on and `s1.a` takes its name
        // is not `s1.a`'s, which `s1.a` brings into `s2`.
        let index_of = |schema: &str, table: &str| KeyNameHolder {
            name: TableName::new(schema, "n_pkey"),
            owner: Some(TableName::new(schema, table)),
            primary_key: false,
            constraint: false,
            trigger: None,
            clones_to_partitions: false,
            parent_trigger: None,
        };
        let mut in_s2 = new_table(Some("('s2.n_pkey'::regclass)::text"), None, &[]);
        in_s2.primary_key = Some(unnamed());
        let chain = vec![
            Change::Index(IndexChange::DropIndex {
                table: TableName::new("s2", "b"),
                name: "n_pkey".into(),
            }),
            rename(TableName::new("s2", "b"), TableName::new("s3", "c")),
            rename(TableName::new("s1", "a"), TableName::new("s2", "b")),
            Change::Table(TableChange::CreateTable {
                uid: Uid::derived(UidKind::Table, "s2.n", 0),
                name: TableName::new("s2", "n"),
                table: Box::new(in_s2),
                beside_default: None,
                moves_at_most: None,
            }),
        ];
        let prefixes = key_name_prefixes(&plan(chain.clone()));
        assert!(
            prefixes.contains(&("s1".to_owned(), "n_pkey".to_owned())),
            "{prefixes:?}"
        );
        assert_eq!(
            refused(chain, &[index_of("s1", "a"), index_of("s2", "b")]),
            Vec::<String>::new()
        );
        // Dropping a table of a name leaves a check of that name, which
        // still numbers the key.
        let check_kept = [KeyNameHolder {
            name: TableName::new("app", "n_pkey"),
            owner: Some(TableName::new("app", "t")),
            primary_key: false,
            constraint: true,
            trigger: None,
            clones_to_partitions: false,
            parent_trigger: None,
        }];
        let after_drop = vec![
            Change::Table(TableChange::DropTable {
                uid: Uid::derived(UidKind::Table, "app.n_pkey", 0),
                name: TableName::new("app", "n_pkey"),
                detach_from: None,
            }),
            keyed_as("n", &names("n_pkey1")),
        ];
        assert_eq!(refused(after_drop, &check_kept).len(), 1);
        // Negative: moved after the key, the index is not there yet.
        let late = vec![
            keyed_as("n", &names("n_pkey1")),
            rename(TableName::new("archive", "t"), TableName::new("app", "t")),
        ];
        assert_eq!(refused(late, &held).len(), 1);
    }

    /// #1645: the target is read for every name a key may try: the part all
    /// its candidates share, in its schema, whatever the cut.
    #[test]
    fn key_name_prefixes_cover_every_candidate() {
        let unnamed = pbps_model::PrimaryKey {
            name: None,
            columns: vec!["id".into()],
            storage_parameters: Default::default(),
            filegroup: None,
        };
        let mut t = new_table(None, None, &[]);
        t.primary_key = Some(unnamed.clone());
        assert_eq!(
            key_name_prefixes(&plan(vec![create(t.clone())])),
            [("app".to_owned(), "n_pkey".to_owned())]
        );
        let long = "t".repeat(62);
        let prefixes = key_name_prefixes(&plan(vec![Change::Table(TableChange::CreateTable {
            uid: Uid::derived(UidKind::Table, "app.long", 0),
            name: TableName::new("app", &long),
            table: Box::new(t.clone()),
            beside_default: None,
            moves_at_most: None,
        })]));
        assert_eq!(prefixes, [("app".to_owned(), "t".repeat(49))]);
        for n in [0, 1, 10, 1000] {
            assert!(
                pbps_pg::implicit_primary_key_fallback(&long, n).starts_with(&prefixes[0].1),
                "{n}"
            );
        }
        // A table moved into the key's schema through another brings what
        // it holds from where it starts.
        let hop = |from: (&str, &str), to: (&str, &str)| {
            Change::Table(TableChange::RenameTable {
                uid: Uid::derived(UidKind::Table, "s1.a", 0),
                from: TableName::new(from.0, from.1),
                to: TableName::new(to.0, to.1),
                defaults: Vec::new(),
            })
        };
        let prefixes = key_name_prefixes(&plan(vec![
            hop(("s1", "a"), ("s2", "a")),
            hop(("s2", "a"), ("app", "a")),
            create(t.clone()),
        ]));
        assert_eq!(
            prefixes.iter().map(|(s, _)| s.as_str()).collect::<Vec<_>>(),
            ["app", "s2", "s1"]
        );
        // Negative: a named key reads nothing.
        t.primary_key.as_mut().unwrap().name = Some("pk_n".into());
        assert!(key_name_prefixes(&plan(vec![create(t)])).is_empty());
    }

    /// A one-statement change's relation arrives after its own text: an
    /// index whose filter or expression names the index, and a view naming
    /// the view, are refused (#1617 review). Another relation that already
    /// arrived is not, and a new table naming itself is not (see
    /// `a_new_tables_own_indexes_arrive_after_its_expressions`).
    #[test]
    fn a_change_naming_the_relation_it_creates_is_refused() {
        let own = "('app.ix_self'::regclass)::oid > 0";
        assert!(refusal_of(&plan(vec![add_index("ix_self", Some(own))]), &*pg()).is_err());
        let mut expression = add_index("ix_self", None);
        if let Change::Index(IndexChange::AddIndex { index, .. }) = &mut expression {
            index.columns[0].key = pbps_model::IndexKey::Expression(format!("({own})::int"));
        }
        assert!(refusal_of(&plan(vec![expression]), &*pg()).is_err());
        assert_eq!(
            refusal_of(
                &plan(vec![
                    add_index("ix_other", None),
                    add_index("ix_self", Some("('app.ix_other'::regclass)::oid > 0")),
                ]),
                &*pg()
            ),
            Ok(())
        );
        let view = |name: &str, names: &str| {
            Change::Module(ModuleChange::CreateModule {
                id: id(name),
                module: Box::new(module(
                    ModuleKind::View,
                    &format!("SELECT ('{names}'::regclass)::text AS x"),
                )),
            })
        };
        assert!(refusal_of(&plan(vec![view("app.v", "app.v")]), &*pg()).is_err());
        assert_eq!(
            refusal_of(
                &plan(vec![view("app.w", "app.w0"), view("app.v", "app.w")]),
                &*pg()
            ),
            Ok(())
        );
    }

    /// A literal is a relation's name as `regclass` input reads it: unquoted
    /// parts fold to lower case, quoted ones are verbatim, and a catalog
    /// before the schema is allowed. Anything more is no name.
    #[test]
    fn a_relation_literal_is_read_as_regclass_input_reads_it() {
        let some =
            |schema: Option<&str>, name: &str| Some((schema.map(Into::into), name.to_owned()));
        assert_eq!(relation_literal("ix"), some(None, "ix"));
        assert_eq!(relation_literal(" App . IX "), some(Some("app"), "ix"));
        assert_eq!(
            relation_literal("\"App\".\"My \"\"ix\""),
            some(Some("App"), "My \"ix")
        );
        assert_eq!(relation_literal("db.app.ix"), some(Some("app"), "ix"));
        // Measured on 18 (#1589 review): an unquoted part runs to a dot or
        // white space, only ASCII letters fold, and digits alone are an OID.
        assert_eq!(relation_literal("app.a-b"), some(Some("app"), "a-b"));
        assert_eq!(relation_literal("app.IXÄ"), some(Some("app"), "ixÄ"));
        assert_eq!(relation_literal("\"1259\""), some(None, "1259"));
        // `-` exactly is OID 0; spaced or quoted, it is a name.
        assert_eq!(relation_literal(" -"), some(None, "-"));
        // A vertical tab is white space to the input; a no-break space is not.
        assert_eq!(relation_literal("pg_class\x0b"), some(None, "pg_class"));
        assert_eq!(relation_literal("app\x0b.\x0bix"), some(Some("app"), "ix"));
        assert_eq!(relation_literal("ix\u{a0}"), some(None, "ix\u{a0}"));
        assert_eq!(relation_literal("\"-\""), some(None, "-"));
        // Each part is cut to 63 bytes on a character boundary, quoted or
        // not, after folding (#1593, measured on 18).
        let a = |n: usize| "a".repeat(n);
        assert_eq!(
            relation_literal(&format!("app.{}", a(64))),
            some(Some("app"), &a(63))
        );
        assert_eq!(
            relation_literal(&format!("app.\"{}\"", a(64))),
            some(Some("app"), &a(63))
        );
        assert_eq!(
            relation_literal(&format!("app.{}", "A".repeat(64))),
            some(Some("app"), &a(63))
        );
        // Past the limit with other characters inside it, the cut depends
        // on the database's encoding, so the part is kept whole; past it with
        // ASCII up to the limit, it does not.
        let long = format!("{}éb", a(62));
        assert_eq!(
            relation_literal(&format!("app.\"{long}\"")),
            some(Some("app"), &long)
        );
        assert_eq!(
            relation_literal(&format!("app.\"{}é\"", a(63))),
            some(Some("app"), &a(63))
        );
        assert_eq!(
            relation_literal(&format!("{}.ix", "s".repeat(70))),
            some(Some(&"s".repeat(63)), "ix")
        );
        // Exactly 63 is kept whole.
        assert_eq!(relation_literal(&a(63)), some(None, &a(63)));
        for not_a_name in ["", "a b", "app.", ".ix", "a.b.c.d", "\"open", "1259", "-"] {
            assert_eq!(relation_literal(not_a_name), None, "{not_a_name:?}");
        }
    }
}

#[cfg(test)]
pub(crate) mod generated_tests;
