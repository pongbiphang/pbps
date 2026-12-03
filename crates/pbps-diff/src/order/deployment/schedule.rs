//! The one entry point that finishes a plan's order after the differ sorted it
//! (#1955, DEC-1955.1).
//!
//! Every place that shows or runs a plan used to remember which reordering
//! passes to run. `plan --db` ran them all, bootstrap re-ran three, and the
//! offline preview ran none, so the preview of a new table whose default calls
//! a new function put the table first (#1598). [`schedule`] holds the list
//! once: a caller gives it the plan, what the declarations say, and whatever
//! it has read from a catalog, and gets back the plan in the order `plan --db`
//! would give it from the same facts.
//!
//! The passes themselves are private to [`super`], so the compiler refuses a
//! call from any other module of this crate. Role drops are ordered inside
//! `pbps-diff::order` once their memberships are supplied (DEC-1959.1).
//!
//! This changes which call sites order a plan, not how a plan is ordered: the
//! passes run in `plan --db`'s order, and a caller that supplies the same
//! facts gets the order it always got.

use crate::order::PlanningPlan;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use crate::order::catalog::Dependent;
use pbps_dialect::Dialect;
use pbps_model::ColumnChange;
use pbps_model::ConstraintChange;
use pbps_model::ModuleChange;
use pbps_model::PartitionChange;
use pbps_model::RoleChange;
use pbps_model::TableChange;
use pbps_model::TypeValueChange;
use pbps_model::{Change, ChangeSet, ModuleDeps, ModuleId, Schema};

use super::{
    Sources, after_the_rebuilds, after_the_rows_that_leave, after_their_parents_defaults,
    before_its_partitions_indexes, dropped_modules, released, settle_public_execution,
    split_moving_defaults, split_new_tables, standing_partitions, take_public_execution, weave,
};

/// What the declarations and the baseline say. None of it needs a database, so
/// every caller has it, the offline preview included.
#[derive(Clone, Copy)]
pub struct Declarations<'a> {
    /// The declared schema.
    pub schema: &'a Schema,
    /// The baseline the plan departs from and the identities the plan ends in.
    pub sources: Sources<'a>,
    /// The `depends_on:` annotations the identifier scan cannot see.
    pub annotations: &'a pbps_model::object_ref::Annotations,
}

impl Declarations<'_> {
    /// The module-to-module edges the ordering passes read, derived once from
    /// the annotations (DEC-2469.6); the other references are the transient
    /// contract's, not theirs.
    pub fn module_deps(&self) -> ModuleDeps {
        self.annotations.modules(self.schema)
    }
}

/// What a module drop's catalog dependents are, per dropped module, deepest
/// first (`modules::dependents`).
pub type ModuleDependents = BTreeMap<ModuleId, Vec<Dependent>>;

/// The members of each role the plan drops, by role name.
pub type RoleMembers = BTreeMap<pbps_model::RoleName, Vec<pbps_model::RoleName>>;

/// What a caller has read from a catalog. A fact is `Some` once it was read,
/// even when what was read is empty; `None` means nobody asked. The two never
/// share a representation, so a pass cannot take a database that was never
/// consulted for one that holds nothing. `Facts::default()` is the offline
/// case: no catalog, so no fact.
#[derive(Clone, Copy, Default)]
pub struct Facts<'a> {
    module_dependents: Option<&'a ModuleDependents>,
    role_members: Option<&'a RoleMembers>,
    policy_dependents: Option<&'a crate::order::row_security::PolicyDependents>,
    membership_catalog: Option<&'a pbps_model::operation::MembershipCatalog>,
}

impl<'a> Facts<'a> {
    /// The dependents of every module the plan drops or rebuilds, as read.
    pub fn with_module_dependents(self, found: &'a ModuleDependents) -> Self {
        Self {
            module_dependents: Some(found),
            ..self
        }
    }

    /// Exact policies on each edited column, including successful empty reads.
    pub fn with_policy_dependents(
        self,
        policies: &'a crate::order::row_security::PolicyDependents,
    ) -> Self {
        Self {
            policy_dependents: Some(policies),
            ..self
        }
    }

    /// The stored columns of the partition families whose membership and
    /// columns change in one plan (`boundary_catalog_tables`), read in the
    /// same call and transaction as the module dependents.
    pub fn with_membership_catalog(
        self,
        stored: &'a pbps_model::operation::MembershipCatalog,
    ) -> Self {
        Self {
            membership_catalog: Some(stored),
            ..self
        }
    }

    /// What `with_membership_catalog` carried, if anyone asked.
    pub fn membership_catalog(&self) -> Option<&'a pbps_model::operation::MembershipCatalog> {
        self.membership_catalog
    }

    /// The members of every role the plan drops, as read. A dropped role the
    /// map does not name has none.
    pub fn with_role_members(self, members: &'a RoleMembers) -> Self {
        Self {
            role_members: Some(members),
            ..self
        }
    }
}

/// A pass that did not run because the fact it needs was not supplied.
/// Reported, so that an order made without a catalog is not read as one made
/// with it. Its words are the preview's, the one caller that has no catalog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Skipped {
    /// `weave` needs the dependents of every module the plan drops or
    /// rebuilds. With it goes the set of columns it leaves released, which is
    /// read from what it found: where it does not run, no module drop waits
    /// for a release.
    Weave,
    /// Role-drop ordering needs the members of every role the plan drops.
    RoleDrops,
    /// Referenced edits and table drops wait for policy owners the plan drops.
    PolicyDependents,
}

impl Skipped {
    /// The stable id of the note a JSON report carries for it (SPEC §9.8:
    /// offline uncertainty is the same evidence in both reports).
    pub fn id(&self) -> &'static str {
        match self {
            Self::Weave => "plan.module-dependents-unread",
            Self::RoleDrops => "plan.role-members-unread",
            Self::PolicyDependents => "plan.policy-dependents-unread",
        }
    }
}

impl fmt::Display for Skipped {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Weave => {
                "What depends on a dropped or rebuilt module is removed before it and put back \
                 after; `pbps plan --db` lists it for the target, this preview cannot."
            }
            Self::PolicyDependents => {
                "A policy's table drop precedes changes to tables or columns it references; `pbps plan --db` \
                 reads those policy dependencies for the target, this preview cannot."
            }
            Self::RoleDrops => {
                "A dropped role's members are removed first; `pbps plan --db` lists them for \
                 the target, this preview cannot."
            }
        })
    }
}

/// The shared schedule's result and what it took to get there.
///
/// ```compile_fail
/// use pbps_diff::order::{Differ, deployment::schedule::Scheduled};
/// use pbps_dialect::MinimalDialect;
/// fn skip(scheduled: Scheduled<Differ, MinimalDialect>) {
///     let _ = scheduled.changes.ordered(pbps_model::PlanMode::Transactional, &MinimalDialect);
/// }
/// ```
///
/// ```compile_fail
/// use pbps_diff::order::{Differ, PlanView, deployment::schedule::Scheduled};
/// use pbps_dialect::{MinimalDialect, lower::{Lowering, lower_all}};
/// fn lower<E: Lowering<Input = dyn PlanView<MinimalDialect>>>(
///     scheduled: &Scheduled<Differ, MinimalDialect>, emitter: &E,
/// ) {
///     let _ = lower_all(&scheduled.changes as &dyn PlanView<MinimalDialect>, emitter);
/// }
/// ```
///
/// ```compile_fail
/// use pbps_diff::order::{Differ, deployment::schedule::Scheduled, seal};
/// use pbps_dialect::MinimalDialect;
/// fn seal_early(scheduled: Scheduled<Differ, MinimalDialect>, wire: pbps_model::SavedPlan) {
///     let _ = seal::<MinimalDialect>(scheduled.changes, wire);
/// }
/// ```
///
/// ```
/// use pbps_diff::{Side, diff, order::{finish, deployment::{
///     Sources, schedule::{Declarations, Facts, schedule},
/// }}};
/// use pbps_dialect::MinimalDialect;
/// use pbps_model::{Hints, IdsFile, PlanMode, Schema};
/// let schema = Schema::default();
/// let ids = IdsFile::default();
/// let side = Side { schema: &schema, ids: &ids };
/// let hints = Hints::default();
/// let plan = diff(side, side, &MinimalDialect, &hints).unwrap();
/// let scheduled = schedule(finish::standalone(plan), &Declarations {
///     schema: &schema, sources: Sources { before: side, after: &ids },
///     annotations: &hints.annotations,
/// }, &Facts::default(), &MinimalDialect).unwrap();
/// let inputs = finish::Inputs {
///     before: side, after: side, modules: &Default::default(),
/// };
/// let finished = finish::offline(scheduled.changes, inputs, &MinimalDialect).unwrap();
/// let ordered = finished.ordered(PlanMode::Transactional, &MinimalDialect);
/// assert!(ordered.changes().changes.is_empty());
/// ```
pub struct Scheduled<
    S: crate::order::RouteState<D> = crate::order::Draft,
    D: Dialect + ?Sized = dyn Dialect,
> {
    pub changes: PlanningPlan<S::Output>,
    /// Changes the passes added: a dependent put back around a module, a
    /// partition's own default set again.
    pub added: usize,
    /// Parts split out of a table the plan creates.
    pub split: usize,
    /// Additions moved after the function they call.
    pub moved: usize,
    /// Passes that needed a fact the caller did not have.
    pub skipped: Vec<Skipped>,
}

impl<S: crate::order::RouteState<D>, D: Dialect + ?Sized> fmt::Debug for Scheduled<S, D> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Scheduled")
            .field("changes", &self.changes)
            .field("added", &self.added)
            .field("split", &self.split)
            .field("moved", &self.moved)
            .field("skipped", &self.skipped)
            .finish()
    }
}

/// Why no order performs the plan, or why it could not be formed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal(String);

impl Refusal {
    /// A refusal of the PostgreSQL module passes, worded as `plan --db` always
    /// worded it.
    fn module_passes(why: impl fmt::Display) -> Self {
        Self(format!("module_dependents (PostgreSQL): {why}"))
    }

    fn module_passes_for(dialect: &dyn Dialect, why: impl fmt::Display) -> Self {
        if dialect.name() == "sqlite" {
            Self(format!("module_dependents (SQLite): {why}"))
        } else {
            Self::module_passes(why)
        }
    }
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Refusal {}

/// Judges the refusals the differ deferred for a plan with annotations, now
/// that its order has settled. A SQL Server computed column that may call a
/// function the plan alters or creates is refused unless the plan orders the
/// function's installation before the column's: a typed annotation can state
/// that, and a module-only plan defers nothing (it never builds the contract).
/// Catalog collation checks still judge new calls on the connected path.
// Only the creation/function transitions below grant this capability.
#[allow(clippy::wildcard_enum_match_arm)]
fn discharge_deferred<S>(
    cs: &PlanningPlan<S>,
    dialect: &(impl Dialect + ?Sized),
) -> Result<(), String> {
    if cs.deferred().is_empty() {
        return Ok(());
    }
    let edges: BTreeSet<_> = cs
        .annotation_edges()?
        .iter()
        .map(|e| (e.before, e.after))
        .collect();
    let changes = &cs.changes().changes;
    let mut owners = BTreeMap::new();
    let mut transitions: BTreeMap<String, Vec<_>> = BTreeMap::new();
    for (at, p) in changes.iter().enumerate() {
        match &p.change {
            Change::Column(ColumnChange::AddComputedColumn {
                table,
                name,
                computed,
            }) => {
                owners.insert(table.column(name), (at, &computed.expression));
            }
            Change::Table(TableChange::CreateTable { name, table, .. }) => {
                for (column, computed) in &table.computed {
                    owners.insert(name.column(column), (at, &computed.expression));
                }
            }
            _ => {}
        }
        let (id, kind, installed) = match &p.change {
            Change::Module(ModuleChange::CreateModule { id, module })
            | Change::Module(ModuleChange::AlterModule { id, module }) => (id, module.kind, true),
            Change::Module(ModuleChange::DropModule { id, kind }) => (id, *kind, false),
            _ => continue,
        };
        if kind == pbps_model::ModuleKind::Function {
            let name = id.object_name();
            transitions
                .entry(name.name.clone())
                .or_default()
                .push((at, name, installed));
        }
    }
    let mut checked_pairs = BTreeSet::new();
    for error in cs.deferred() {
        let crate::DiffError::ComputedFunctionChanged {
            computed, function, ..
        } = error
        else {
            unreachable!()
        };
        // Multiple schema spellings can produce the same lexical refusal.
        if !checked_pairs.insert((computed.clone(), function.clone())) {
            continue;
        }
        let Some(&(owner, expression)) = owners.get(computed) else {
            return Err(error.to_string());
        };
        // Every matching transition must finish before installation. A later
        // alter/drop or an unannotated alias cannot borrow another edge's proof.
        let mut checked = false;
        for (at, name, installed) in transitions.get(function).into_iter().flatten() {
            if dialect.may_name_qualified(expression, &name.schema, &name.name) {
                if !installed || *at >= owner || !edges.contains(&(*at, owner)) {
                    return Err(error.to_string());
                }
                checked = true;
            }
        }
        if !checked {
            return Err(error.to_string());
        }
    }
    Ok(())
}

/// Finishes the order of `changes`: every pass that reorders a plan after the
/// differ, in the order `plan --db` runs them. A pass that needs a fact `facts`
/// does not hold is skipped and named in [`Scheduled::skipped`]; it is never
/// run over an empty read.
///
/// The plan is taken and returned rather than edited, so a refusal leaves no
/// half-ordered plan behind.
pub fn schedule<S: crate::order::RouteState<D>, D: Dialect>(
    cs: PlanningPlan<S>,
    declared: &Declarations<'_>,
    facts: &Facts<'_>,
    dialect: &D,
) -> Result<Scheduled<S, D>, Refusal> {
    scheduled::<S, D>(cs, declared, facts, dialect)
}

/// Semantic observation cannot produce a real engine's certificate.
#[cfg(any(test, feature = "test-fixtures"))]
pub fn schedule_semantic<S: crate::order::RouteState<dyn Dialect>>(
    cs: PlanningPlan<S>,
    declared: &Declarations<'_>,
    facts: &Facts<'_>,
    dialect: &(dyn Dialect + 'static),
) -> Result<Scheduled<S, dyn Dialect>, Refusal> {
    scheduled::<S, dyn Dialect>(cs, declared, facts, dialect)
}

fn scheduled<S: crate::order::RouteState<D>, D: Dialect + ?Sized>(
    cs: PlanningPlan<S>,
    declared: &Declarations<'_>,
    facts: &Facts<'_>,
    dialect: &dyn Dialect,
) -> Result<Scheduled<S, D>, Refusal> {
    crate::order::plan::reject_pending_rebuild(cs.changes(), cs.boundaries.rebuilt())
        .map_err(Refusal)?;
    let module_deps = declared.module_deps();
    let mut cs: PlanningPlan = crate::order::plan::state(cs);
    crate::order::generated::inline_contexts(&mut cs, dialect);
    // Explicit operation proposals use this route too; they carry the same
    // boundary obligations as a proposal produced by the guarded differ.
    if dialect.partition_meetings() {
        let after = crate::Side {
            schema: declared.schema,
            ids: declared.sources.after,
        };
        let pending = crate::order::boundaries::meetings(declared.sources.before, after, &cs);
        cs.pending_boundaries(
            pending,
            if dialect.rebuilds_modules() {
                pbps_model::operation::ModuleEdits::Rebuilt
            } else {
                pbps_model::operation::ModuleEdits::InPlace
            },
        );
    }
    let (mut added, mut split, mut moved) = (0, 0, 0);
    let mut skipped = Vec::new();
    // The route of an engine whose module edit is a drop and a create: the
    // passes below place each rebuilt module among what holds it. An engine
    // that edits a module in place takes the other branch.
    if dialect.rebuilds_modules() {
        // Out of the way of the reordering passes, and back beside each
        // routine's final `CREATE` once they are done (#687).
        let decisions = take_public_execution(&mut cs);
        match facts.module_dependents {
            Some(found) => {
                added += weave(&mut cs, found, declared.schema, declared.sources, dialect)
                    .map_err(Refusal::module_passes)?;
            }
            // Nothing to weave without a module drop; with one, its
            // dependents are the catalog's to name.
            None if !dropped_modules(&cs).is_empty() => skipped.push(Skipped::Weave),
            None => {}
        }
        let ids = [declared.sources.after, declared.sources.before.ids];
        split += split_new_tables(&mut cs, &ids, &module_deps, dialect)
            .map_err(Refusal::module_passes)?;
        let releases = match facts.module_dependents {
            Some(found) => {
                let partitions = standing_partitions(declared.schema, &cs);
                let view = super::sources::Projection::of(
                    &declared.sources,
                    &cs.changes,
                    declared.schema,
                    found.values().flatten(),
                    &cs.boundaries.parents(),
                )
                .map_err(Refusal)?;
                released(&cs, found, &partitions, &view)
            }
            // `weave` did not run, so no module drop was placed after the
            // change that releases a column: none is released.
            None => BTreeSet::new(),
        };
        // A create that moves rows out of a DEFAULT is not held with the rest
        // (#1763 review).
        split_moving_defaults(&mut cs, declared.schema, dialect);
        let mut handovers = crate::order::Schedule::new(cs.changes.len());
        let type_change = |change: &Change| {
            matches!(
                change,
                Change::TypeValue(TypeValueChange::AddEnumValue { .. })
                    | Change::TypeValue(TypeValueChange::RenameEnumValue { .. })
                    | Change::TypeValue(TypeValueChange::EnumRebuild { .. })
                    | Change::Type(_)
            )
        };
        if cs.changes.iter().any(|p| type_change(&p.change))
            || declared
                .sources
                .before
                .schema
                .modules
                .values()
                .any(|m| dialect.declares_a_constraint(m))
        {
            let slots = crate::order::slots::handovers(
                &cs.changes,
                declared.sources.before,
                crate::Side {
                    schema: declared.schema,
                    ids: declared.sources.after,
                },
                dialect,
                &Default::default(),
            )
            .map_err(Refusal)?;
            // Declared type and constraint-trigger handovers join this
            // existing settlement. Other slots keep their established route
            // (DEC-1635.3, DEC-2100.1).
            for edge in slots.constraints() {
                if type_change(&cs.changes[edge.before].change)
                    || type_change(&cs.changes[edge.after].change)
                    || (matches!(
                        &cs.changes[edge.before].change,
                        Change::Module(ModuleChange::AlterModule {
                            id: ModuleId::Trigger { .. },
                            ..
                        }) | Change::Module(ModuleChange::DropModule {
                            id: ModuleId::Trigger { .. },
                            ..
                        })
                    ) && matches!(
                        &cs.changes[edge.after].change,
                        Change::Constraint(ConstraintChange::AddCheck { .. })
                            | Change::Constraint(ConstraintChange::AddForeignKey { .. })
                            | Change::Constraint(ConstraintChange::AddUnique { .. })
                            | Change::Constraint(ConstraintChange::SetPrimaryKey {
                                to: Some(_),
                                ..
                            })
                            | Change::Table(TableChange::CreateTable { .. })
                            | Change::Partition(PartitionChange::AttachPartition { .. })
                    ))
                {
                    handovers.edge(edge.before, edge.after, edge.source, edge.reason);
                }
            }
            keep_handover_dependents(&cs, declared, dialect, cs.captured(), &mut handovers)?;
        }
        moved += after_the_rebuilds(
            &mut cs,
            &releases,
            &module_deps,
            declared.schema,
            handovers,
            dialect,
        )
        .map_err(Refusal::module_passes)?;
        // A partition's own default after its parent's, wherever the passes
        // above left that (#1588).
        added += after_their_parents_defaults(&mut cs, declared.schema, &ids, dialect)
            .map_err(Refusal::module_passes)?;
        // And a parent's new index ahead of the partition indexes it could
        // take (#1745 review).
        before_its_partitions_indexes(&mut cs, declared.schema, dialect)
            .map_err(Refusal::module_passes)?;
        // And a partition's drop after the rows that stop referencing it
        // (#1553).
        after_the_rows_that_leave(&mut cs, declared.schema).map_err(Refusal::module_passes)?;
        settle_public_execution(&mut cs, decisions);
    } else {
        // Expose annotation demands before any catalog-holder settlement;
        // an indivisible prefix can otherwise manufacture an annotation cycle.
        if cs.annotations.as_ref().is_some_and(|a| a.extended) {
            // Use the existing creation expansion/settlement seam on SQL Server
            // too. Empty demand retains its historical ordinary route exactly.
            split += crate::order::generated::expand(
                &mut cs,
                declared.sources.after,
                &module_deps,
                dialect,
            )
            .map_err(Refusal::module_passes)?;
            crate::order::generated::settle(&mut cs, declared.schema, &module_deps, dialect)
                .map_err(Refusal::module_passes)?;
        }
        if let Some(found) = facts.module_dependents {
            // Explicit SQL Server routine drops and SQLite view edits/drops
            // weave their catalog dependents through the shared pass.
            added += weave(&mut cs, found, declared.schema, declared.sources, dialect)
                .map_err(|why| Refusal::module_passes_for(dialect, why))?;
            // Normalization invalidates positional proof. Restore the weave's
            // edges together with the requirements of its restored holders:
            // moving a DEFAULT without its consumers can silently write NULL.
            let mut handovers = crate::order::Schedule::new(cs.changes.len());
            crate::order::row_security::module_constraints(
                &mut handovers,
                super::module_order(&cs, found, declared.schema, declared.sources, dialect)
                    .map_err(|why| Refusal::module_passes_for(dialect, why))?,
            )
            .map_err(Refusal)?;
            keep_handover_dependents(&cs, declared, dialect, cs.captured(), &mut handovers)?;
            cs = handovers
                .settle(cs.clone())
                .map_err(|why| Refusal(why.describe(&cs)))?
                .changes;
        }
    }
    // The differ sorted the role drops before it could know who holds whom;
    // once the members are in, a role holding another dropped role goes
    // first, or its `DROP MEMBER` names a principal already gone (DECISIONS
    // 127, 139). This pass moves only the drops, among their own places, so
    // it commutes with the rest.
    if cs
        .changes
        .iter()
        .any(|p| matches!(p.change, Change::Role(RoleChange::DropRole { .. })))
    {
        match facts.role_members {
            Some(members) => {
                crate::order::writebacks::role_members(&mut cs, members);
                cs = crate::order::role_drops(cs).map_err(Refusal)?;
            }
            None => skipped.push(Skipped::RoleDrops),
        }
    }
    cs = crate::order::before_rewrites(
        cs,
        declared.sources.before,
        crate::Side {
            schema: declared.schema,
            ids: declared.sources.after,
        },
        dialect,
        &module_deps,
        facts.membership_catalog(),
    )
    .map_err(Refusal)?;
    let edges = crate::order::row_security::edges(cs.changes.iter().map(|p| &p.change));
    let releases = if dialect.manages_row_security() {
        match facts.policy_dependents {
            Some(found) => {
                crate::order::row_security::policy_releases(&cs, declared.sources.after, found)
                    .map_err(Refusal::module_passes)?
            }
            None => {
                if cs
                    .changes
                    .iter()
                    .any(|p| crate::order::row_security::policy_target_uid(&p.change).is_some())
                {
                    skipped.push(Skipped::PolicyDependents);
                }
                Vec::new()
            }
        }
    } else {
        Vec::new()
    };
    if !edges.is_empty() || !releases.is_empty() {
        let done = (|| {
            let schedule = if releases.is_empty() {
                crate::order::Schedule::new(cs.changes.len())
            } else {
                // Preserve the existing combined graph and its refusal priority.
                policy_release_schedule(&cs, declared, facts, dialect)?
            };
            crate::order::row_security::settle(cs.clone(), schedule, &releases).map_err(Refusal)
        })();
        cs = done?;
    }
    // The complete typed plan proves which additions finish a newly
    // generated table, even if an older lowering added them separately.
    crate::order::writebacks::creation_risks(&mut cs, declared.sources.after, dialect);
    refuse_type_slots(&cs, declared, dialect)?;
    // The verifier runs on the order this entry point settles, in tests and
    // debug builds (#1954, DEC-1954.6). On a connected SQL Server plan the
    // computed-column pass still follows, so that pair is recorded and not
    // failed here; `deploy` checks the order that runs.
    // Debug assertions alone, not `cfg(test)`: `pbps-diff` is compiled
    // without its own `cfg(test)` here, so a release test build has no
    // observer to call.
    #[cfg(debug_assertions)]
    crate::order::shadow::observe_scheduled(
        declared.sources.before,
        crate::Side {
            schema: declared.schema,
            ids: declared.sources.after,
        },
        dialect,
        &module_deps,
        &cs,
        crate::order::shadow::Stage::Differ,
        None,
        cs.captured(),
    )
    .map_err(|e| Refusal(e.to_string()))?;
    crate::order::boundaries::replay(
        &mut cs,
        declared.sources.before,
        crate::Side {
            schema: declared.schema,
            ids: declared.sources.after,
        },
        dialect,
        facts.membership_catalog(),
    )
    .map_err(Refusal)?;
    cs.boundaries.ensure(&cs).map_err(Refusal)?;
    discharge_deferred(&cs, dialect).map_err(Refusal)?;
    Ok(Scheduled {
        changes: crate::order::plan::state::<_, S::Output>(cs),
        added,
        split,
        moved,
        skipped,
    })
}

// Class order has not settled Types handovers yet (DEC-1635.3). Replay only
// after the shared scheduler has placed releases before their claims.
fn refuse_type_slots(
    cs: &ChangeSet,
    declared: &Declarations<'_>,
    dialect: &dyn Dialect,
) -> Result<(), Refusal> {
    use pbps_model::operation::{ModuleEdits, Operations, PlanOwners, Snapshot};

    let mode = if dialect.rebuilds_modules() {
        ModuleEdits::Rebuilt
    } else {
        ModuleEdits::InPlace
    };
    let operations = Operations::of_plan(&cs.changes, mode);
    let names = pbps_model::plan_names::PlanNames::of(&cs.changes, declared.sources.after)
        .map_err(|error| Refusal(error.to_string()))?;
    let owners = PlanOwners::new(names, declared.sources.before.ids, declared.sources.after);
    let before = Snapshot {
        schema: declared.sources.before.schema,
        ids: declared.sources.before.ids,
    };
    let slots = crate::order::slots::analyse(operations.as_slice(), &owners, before, dialect);
    for violation in crate::order::slots::verify(
        operations.as_slice(),
        &slots,
        dialect,
        None,
        &owners,
        before,
        crate::order::slots::Unknowns::Dropped,
    )
    .map_err(|error| Refusal(error.to_string()))?
    .0
    {
        if let crate::order::slots::SlotViolation::Contested { slot, .. }
        | crate::order::slots::SlotViolation::IntermediateHeld { slot, .. } = violation
            && let pbps_dialect::slots::Namespace::Types(schema) = slot.namespace
            && let Ok(name) = pbps_model::TypeRef::new(&schema, &slot.name)
        {
            return Err(Refusal(
                crate::DiffError::TypeLifecycleUnsupported {
                    name,
                    reason: "pg_type name is already occupied by another declaration".into(),
                }
                .to_string(),
            ));
        }
    }
    Ok(())
}

/// A sinking claimer or restored holder takes its dependents with it. Read
/// those edges from the effects rather than listing FK/key pairs: the same requirement can
/// belong to another operation, or itself have readers (DEC-2100.3).
fn keep_handover_dependents(
    cs: &ChangeSet,
    declared: &Declarations<'_>,
    dialect: &dyn Dialect,
    captured: &pbps_model::operation::Captured,
    handovers: &mut crate::order::Schedule,
) -> Result<(), Refusal> {
    use crate::order::{Schedule, Source, edges, shadow};
    use pbps_model::operation::{ModuleEdits, Operations, PlanOwners, Snapshot};

    let mut pending: BTreeSet<_> = handovers
        .constraints()
        .iter()
        .filter(|edge| {
            edge.after < edge.before
                || edge.reason == pbps_model::resolver::OrderReason::Restoration
        })
        .map(|edge| edge.after)
        .collect();
    if pending.is_empty() {
        return Ok(());
    }
    let operations = Operations::of_plan(
        &cs.changes,
        if dialect.rebuilds_modules() {
            ModuleEdits::Rebuilt
        } else {
            ModuleEdits::InPlace
        },
    );
    let names = pbps_model::plan_names::PlanNames::of(&cs.changes, declared.sources.after)
        .map_err(|error| Refusal(error.to_string()))?;
    let owners = PlanOwners::new(names, declared.sources.before.ids, declared.sources.after);
    let before = Snapshot {
        schema: declared.sources.before.schema,
        ids: declared.sources.before.ids,
    };
    let after = Snapshot {
        schema: declared.schema,
        ids: declared.sources.after,
    };
    let effects =
        shadow::analyse_captured(&operations, &owners, before, after, dialect, None, captured)
            .map_err(|e| Refusal(e.to_string()))?;
    let step_effects = effects
        .effects()
        .map_err(|unread| Refusal(unread.error.to_string()))?;
    let graph = edges::graph(
        operations.as_slice(),
        step_effects,
        &edges::Baseline::of(before, &owners)
            .map_err(|e| Refusal(e.to_string()))?
            .with_symbolic(effects.symbolic.clone()),
        &declared.module_deps(),
        edges::Checks::ALL,
    );
    let dependencies = Schedule::of_graph(&graph, operations.as_slice());
    let mut seen = BTreeSet::new();
    while let Some(before) = pending.pop_first() {
        if !seen.insert(before) {
            continue;
        }
        for edge in dependencies
            .constraints()
            .iter()
            .filter(|e| e.before == before && e.source.mandatory())
        {
            handovers.edge(edge.before, edge.after, edge.source, edge.reason);
            pending.insert(edge.after);
        }
    }
    // What may give way brings no step along; it only orders two already here.
    // A need is taken whole or not at all: part of one would be held as though
    // a remover left outside could not be the one that runs first.
    let partial: BTreeSet<_> = dependencies
        .constraints()
        .iter()
        .filter(|e| matches!(e.source, Source::AnyRemover(_)) && !seen.contains(&e.before))
        .map(|e| (e.after, e.source))
        .collect();
    for edge in dependencies.constraints() {
        if !edge.source.mandatory()
            && !partial.contains(&(edge.after, edge.source))
            && seen.contains(&edge.before)
            && edge.source.binds_stage(seen.contains(&edge.after))
        {
            handovers.edge(edge.before, edge.after, edge.source, edge.reason);
        }
    }
    Ok(())
}

fn policy_release_schedule(
    cs: &PlanningPlan,
    declared: &Declarations<'_>,
    facts: &Facts<'_>,
    dialect: &dyn Dialect,
) -> Result<crate::order::Schedule, Refusal> {
    let mut schedule = crate::order::row_security::release_schedule(
        cs,
        declared.sources.before,
        crate::Side {
            schema: declared.schema,
            ids: declared.sources.after,
        },
        &declared.module_deps(),
        dialect,
    )
    .map_err(Refusal)?;
    if let Some(found) = facts.module_dependents {
        let edges = super::module_order(cs, found, declared.schema, declared.sources, dialect)
            .map_err(Refusal::module_passes)?;
        crate::order::row_security::module_constraints(&mut schedule, edges).map_err(Refusal)?;
    }
    Ok(schedule)
}

#[cfg(test)]
mod handover_tests {
    use super::*;
    use crate::order::finish::tests::Stated;
    use crate::order::{Constraint, Schedule, Source};
    use pbps_model::operation::{
        Effects, Facet, Incarnation, Lifetime, ObjectKey, Requirement, Resource, Version,
    };
    use pbps_model::{Module, ModuleChange, ModuleKind, PlannedChange};

    /// `a` and `b` each end `app.input` and `c` needs it gone. `c` follows
    /// `a`, so a handover that moves `a` takes `c`; it takes `b` only where
    /// `b` follows `a` too.
    #[test]
    fn a_handover_takes_a_need_whole_or_not_at_all() {
        let create = |name: &str| {
            let definition = Module {
                kind: ModuleKind::View,
                description: None,
                definition: "SELECT 1".into(),
                options: Default::default(),
            };
            PlannedChange::new(Change::Module(ModuleChange::CreateModule {
                id: format!("app.{name}").parse().unwrap(),
                module: Box::new(definition),
            }))
        };
        let changes = ChangeSet {
            changes: ["a", "b", "c", "d"].map(create).into(),
        };
        let mut schema = Schema::default();
        let Change::Module(ModuleChange::CreateModule { module, .. }) = create("input").change
        else {
            unreachable!()
        };
        schema.modules.insert("app.input".parse().unwrap(), *module);
        let input = ObjectKey::Module("app.input".parse().unwrap());
        let follows_a = Requirement::Exists(ObjectKey::Module("app.a".parse().unwrap()));
        // The edges into `c` the handover schedule gains once `a` has sunk.
        let gained = |facts: bool, b_follows: bool| {
            let removes = Effects {
                removes: vec![Resource::Object(input.clone(), Incarnation::Base)],
                ..Default::default()
            };
            let mut b = removes.clone();
            if b_follows {
                b.requires.push(follows_a.clone());
            }
            let mut c = Effects {
                requires: vec![follows_a.clone(), Requirement::Absent(input.clone())],
                ..Default::default()
            };
            if facts {
                c.lifetimes.push(Lifetime::Starts(Version {
                    object: input.clone(),
                    facet: Facet::Shape,
                    incarnation: Incarnation::Final,
                }));
            }
            let steps = vec![
                ("a", removes),
                ("b", b),
                ("c", c),
                ("d", Effects::default()),
            ];
            let dialect = Stated {
                steps,
                ..Default::default()
            };
            let ids = Default::default();
            let declared = Declarations {
                schema: &schema,
                sources: Sources {
                    before: crate::Side {
                        schema: &schema,
                        ids: &ids,
                    },
                    after: &ids,
                },
                annotations: &Default::default(),
            };
            let mut handovers = Schedule::new(4);
            let reason = pbps_model::resolver::OrderReason::Identity;
            handovers.edge(3, 0, Source::Search, reason);
            keep_handover_dependents(
                &changes,
                &declared,
                &dialect,
                &Default::default(),
                &mut handovers,
            )
            .unwrap();
            handovers
                .constraints()
                .iter()
                .filter(|c| c.after == 2)
                .map(|c| (c.before, c.source.mandatory()))
                .collect::<Vec<_>>()
        };
        // Both removers take part: the need comes whole, both pins soft.
        assert_eq!(gained(true, true), [(0, true), (0, false), (1, false)]);
        // `b` is left outside: no part of the need comes.
        assert_eq!(gained(true, false), [(0, true)]);
        // With no lifetime fact the lowest id alone is waited for, and `b`
        // states nothing into `c`.
        assert_eq!(gained(false, true), [(0, true)]);
    }

    #[test]
    fn a_handover_closure_does_not_follow_a_fallback() {
        let create = |name: &str| {
            PlannedChange::new(Change::Module(ModuleChange::CreateModule {
                id: format!("app.{name}").parse().unwrap(),
                module: Box::new(Module {
                    kind: ModuleKind::View,
                    description: None,
                    definition: "SELECT 1".into(),
                    options: Default::default(),
                }),
            }))
        };
        let changes = ChangeSet {
            changes: ["a", "b", "c"].map(create).into(),
        };
        let shared = ObjectKey::Module("app.provider".parse().unwrap());
        // The pairs the handover schedule gains once `a` has sunk.
        let gained = |lifetimes: Vec<Lifetime>| {
            let a = Effects {
                lifetimes,
                rewrites: vec![Resource::Object(shared.clone(), Incarnation::Final)],
                ..Default::default()
            };
            let b = Effects {
                rewrites: vec![Resource::Object(shared.clone(), Incarnation::Final)],
                ..Default::default()
            };
            let c = Effects {
                requires: vec![Requirement::Exists(ObjectKey::Module(
                    "app.a".parse().unwrap(),
                ))],
                ..Default::default()
            };
            let dialect = Stated {
                steps: vec![("a", a), ("b", b), ("c", c)],
                ..Default::default()
            };
            let (schema, ids) = (Schema::default(), Default::default());
            let declared = Declarations {
                schema: &schema,
                sources: Sources {
                    before: crate::Side {
                        schema: &schema,
                        ids: &ids,
                    },
                    after: &ids,
                },
                annotations: &Default::default(),
            };
            let mut handovers = Schedule::new(3);
            handovers.edge(
                2,
                0,
                Source::Search,
                pbps_model::resolver::OrderReason::Identity,
            );
            keep_handover_dependents(
                &changes,
                &declared,
                &dialect,
                &Default::default(),
                &mut handovers,
            )
            .unwrap();
            let constraints = handovers.constraints().iter();
            constraints
                .filter(|c: &&Constraint| c.source != Source::Search)
                .map(|c| (c.before, c.after))
                .collect::<Vec<_>>()
        };
        let stated = vec![Lifetime::Starts(Version {
            object: shared.clone(),
            facet: Facet::Shape,
            incarnation: Incarnation::Final,
        })];
        assert_eq!(gained(stated), [(0, 2)]);
        // With no lifetime fact the second writer follows `a` as `c` does.
        assert_eq!(gained(vec![]), [(0, 1), (0, 2)]);
    }
}
