//! Emission authority belongs to order, never to a mutable draft (DEC-1959.5).

use pbps_dialect::PlanPayload;
use pbps_model::resolver::OrderingProof;
use pbps_model::{ChangeSet, PlanMode};

pub(super) mod sealed {
    pub trait Sealed {}
}

/// An immutable plan accepted by real engine emitters. Implementations are
/// sealed here so a draft or a caller-defined view cannot become executable.
///
/// ```compile_fail
/// struct Unordered(pbps_model::ChangeSet);
/// impl pbps_dialect::PlanPayload for Unordered {
///     fn changes(&self) -> &pbps_model::ChangeSet { &self.0 }
///     fn mode(&self) -> pbps_model::PlanMode { pbps_model::PlanMode::Transactional }
/// }
/// impl pbps_diff::order::PlanView<pbps_dialect::MinimalDialect> for Unordered {}
/// ```
pub trait PlanView<D: ?Sized>: PlanPayload + sealed::Sealed {}

/// Draft inputs have no execution authority, including after arbitrary settlement.
#[derive(Debug, Clone)]
pub struct Draft;
/// The differ's immutable result has completed its existing sort/rename stages.
#[derive(Debug, Clone)]
pub struct Differ;
/// Raw copies never acquire the differ's completed-stage provenance.
/// ```compile_fail
/// let raw = pbps_diff::order::propose(pbps_model::ChangeSet::default());
/// let _: pbps_diff::order::DiffPlan = raw;
/// ```
pub type DiffPlan = PlanningPlan<Differ>;

mod route_state {
    pub trait Sealed<D: ?Sized> {}
}
/// Which immutable inputs may complete the shared route for `D`. A raw
/// proposal stays non-executable; a canonical continuation retains its engine.
/// The sealed state/dialect pair prevents external implementations from
/// assigning a different engine to an existing producer's provenance.
pub trait RouteState<D: pbps_dialect::Dialect + ?Sized>:
    route_state::Sealed<D> + Clone + std::fmt::Debug
{
    type Output: Clone + std::fmt::Debug;
    type Input: Clone + std::fmt::Debug;
}
impl<D: ?Sized> route_state::Sealed<D> for Draft {}
impl<D: pbps_dialect::Dialect + ?Sized> RouteState<D> for Draft {
    type Output = Draft;
    type Input = Draft;
}
impl<D: ?Sized> route_state::Sealed<D> for Differ {}
impl<D: pbps_dialect::Dialect + ?Sized> RouteState<D> for Differ {
    type Output = Canonical<D>;
    type Input = Continuing<D>;
}
/// A declaration build whose shared schedule is its last ordering pass.
#[derive(Debug, Clone)]
pub struct Standalone;
impl<D: ?Sized> route_state::Sealed<D> for Standalone {}
impl<D: pbps_dialect::Dialect + ?Sized> RouteState<D> for Standalone {
    type Output = StandaloneScheduled<D>;
    type Input = Draft;
}

/// The shared schedule's result on the standalone route, before finishing.
pub struct StandaloneScheduled<D: ?Sized>(std::marker::PhantomData<fn(&D) -> &D>);
impl<D: ?Sized> Clone for StandaloneScheduled<D> {
    fn clone(&self) -> Self {
        Self(std::marker::PhantomData)
    }
}
impl<D: ?Sized> std::fmt::Debug for StandaloneScheduled<D> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("StandaloneScheduled")
    }
}

impl<D: ?Sized> route_state::Sealed<D> for Canonical<D> {}
impl<D: pbps_dialect::Dialect + ?Sized> RouteState<D> for Canonical<D> {
    type Output = Canonical<D>;
    type Input = Continuing<D>;
}

/// A scope-annotated producer must finish the shared stages again, retaining
/// its engine while it has no direct execution authority (DEC-1959.5).
pub struct Continuing<D: ?Sized>(std::marker::PhantomData<fn(&D) -> &D>);
impl<D: ?Sized> Clone for Continuing<D> {
    fn clone(&self) -> Self {
        Self(std::marker::PhantomData)
    }
}
impl<D: ?Sized> std::fmt::Debug for Continuing<D> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Continuing")
    }
}
impl<D: ?Sized> route_state::Sealed<D> for Continuing<D> {}
impl<D: pbps_dialect::Dialect + ?Sized> RouteState<D> for Continuing<D> {
    type Output = Canonical<D>;
    type Input = Continuing<D>;
}

pub(crate) fn differ(plan: PlanningPlan) -> DiffPlan {
    state(plan)
}
pub(super) fn state<S, T>(plan: PlanningPlan<S>) -> PlanningPlan<T> {
    let mut done = PlanningPlan::new(plan.payload, plan.origins, plan.logical, plan.proof);
    done.identities = plan.identities;
    done.allocator = plan.allocator;
    done.boundaries = plan.boundaries;
    done.annotations = plan.annotations;
    done.captured = plan.captured;
    done
}

/// This marker is produced only by the complete declaration/catalog route.
pub struct Canonical<D: ?Sized>(std::marker::PhantomData<fn(&D) -> &D>);
impl<D: ?Sized> Clone for Canonical<D> {
    fn clone(&self) -> Self {
        Self(std::marker::PhantomData)
    }
}
impl<D: ?Sized> std::fmt::Debug for Canonical<D> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Canonical")
    }
}
/// A completed route may continue through the existing order-owned connected
/// stages and annotations. Its immutable payload cannot be replaced by a draft.
/// Even running the shared stages on copied raw input cannot impersonate
/// the differ's preceding sort and rename stages.
/// ```compile_fail
/// use pbps_diff::{Side, order::{deployment::{Sources, schedule::{Declarations, Facts, schedule}}, propose}};
/// fn copied_input(dialect: &pbps_dialect::MinimalDialect, inputs: pbps_diff::order::finish::Inputs<'_>) {
/// let schema = pbps_model::Schema::default();
/// let ids = pbps_model::IdsFile::default();
/// let result = schedule(propose(pbps_model::ChangeSet::default()), &Declarations {
///     schema: &schema, sources: Sources { before: Side { schema: &schema, ids: &ids }, after: &ids },
///     annotations: &Default::default(),
/// }, &Facts::default(), dialect).unwrap();
/// let _ = pbps_diff::order::finish::offline(result.changes, inputs, dialect);
/// }
/// ```
pub type CanonicalPlan<D> = PlanningPlan<Canonical<D>>;

pub(super) fn canonical<D: pbps_dialect::Dialect + ?Sized>(
    plan: PlanningPlan,
    _dialect: &D,
) -> Result<CanonicalPlan<D>, String> {
    reject_pending_rebuild(&plan.payload, plan.boundaries.rebuilt())?;
    plan.boundaries.ensure(&plan)?;
    let identities = plan.identities.or_else(|| {
        Some(pbps_model::operation::Operations::expanded(
            plan.logical,
            plan.origins
                .iter()
                .cloned()
                .zip(plan.payload.changes.iter().cloned()),
            pbps_model::operation::ModuleEdits::InPlace,
        ))
    });
    let mut done = PlanningPlan::new(plan.payload, plan.origins, plan.logical, plan.proof);
    done.identities = identities;
    done.allocator = plan.allocator;
    done.boundaries = plan.boundaries;
    done.annotations = plan.annotations;
    done.captured = plan.captured;
    Ok(done)
}
/// An immutable intermediate result. Ordering another stage may replace it,
/// but neither it nor a cloned payload can be passed to an engine.
///
/// ```compile_fail
/// fn execute(plan: &pbps_diff::order::PlanningPlan) {
///     let _: &dyn pbps_diff::order::PlanView<pbps_dialect::MinimalDialect> = plan;
/// }
/// ```
#[derive(Debug, Clone)]
pub struct PlanningPlan<S = Draft> {
    state: std::marker::PhantomData<S>,
    pub(super) payload: ChangeSet,
    pub(super) origins: Vec<pbps_model::operation::Origin>,
    pub(super) logical: usize,
    pub(super) proof: OrderingProof,
    pub(super) identities: Option<pbps_model::operation::Operations>,
    pub(super) allocator: pbps_model::operation::IdAllocator,
    pub(super) boundaries: super::boundaries::Obligations,
    pub(super) annotations: Option<std::sync::Arc<super::annotations::Contract>>,
    /// The bindings a connected capture read, which order this plan wherever
    /// its effects are read again (DEC-2143.8). Carried like `annotations`:
    /// a pass that rebuilds the plan copies it, so no later pass has to be
    /// handed it separately and none can read the lexical guess it replaced.
    pub(super) captured: Option<std::sync::Arc<pbps_model::operation::Captured>>,
}

impl<S> PlanningPlan<S> {
    pub(super) fn new(
        payload: ChangeSet,
        origins: Vec<pbps_model::operation::Origin>,
        logical: usize,
        proof: OrderingProof,
    ) -> Self {
        assert_eq!(payload.changes.len(), origins.len());
        Self {
            state: std::marker::PhantomData,
            payload,
            origins,
            logical,
            proof,
            identities: None,
            allocator: pbps_model::operation::IdAllocator::logical(logical),
            boundaries: Default::default(),
            annotations: None,
            captured: None,
        }
    }
    pub(crate) fn pending_boundaries(
        &mut self,
        pending: impl IntoIterator<Item = super::boundaries::Boundary>,
        modules: pbps_model::operation::ModuleEdits,
    ) {
        self.boundaries.require(pending, modules, &self.payload);
        if !self.boundaries.is_empty() && self.identities.is_none() {
            self.identities = Some(pbps_model::operation::Operations::expanded(
                self.logical,
                self.origins
                    .iter()
                    .cloned()
                    .zip(self.payload.changes.iter().cloned()),
                modules,
            ));
            self.allocator.reserve(self.identities.as_ref().unwrap());
        }
    }
    /// Attach checked, transient intent before the existing expansion/settlement
    /// route. Module edits use the same engine policy as operation definitions;
    /// boundary shape cannot prove that an edited provider stays available.
    /// It cannot enter the saved wire contract before YAML activation.
    pub fn with_annotations(
        mut self,
        before: pbps_model::operation::Snapshot<'_>,
        after: pbps_model::operation::Snapshot<'_>,
        base: &pbps_model::object_ref::ObjectDeps,
        goal: &pbps_model::object_ref::ObjectDeps,
        modules: pbps_model::operation::ModuleEdits,
    ) -> Result<Self, String> {
        self.annotations = Some(std::sync::Arc::new(super::annotations::Contract::of(
            &self, before, after, base, goal, modules,
        )?));
        Ok(self)
    }
    /// Keep refusals the annotation edges may still discharge once the plan is
    /// scheduled (`deployment::schedule`). A plan without a contract has none.
    pub(crate) fn defer(&mut self, errors: Vec<crate::DiffError>) {
        if let Some(contract) = &mut self.annotations {
            std::sync::Arc::make_mut(contract).deferred = errors;
        }
    }
    pub(crate) fn deferred(&self) -> &[crate::DiffError] {
        self.annotations.as_ref().map_or(&[], |a| &a.deferred)
    }
    /// Order this plan, wherever its effects are read, by what the run
    /// captured. An empty capture is none.
    pub fn with_captured(mut self, captured: &pbps_model::operation::Captured) -> Self {
        self.captured = (!captured.is_empty()).then(|| std::sync::Arc::new(captured.clone()));
        self
    }
    /// Whether a capture orders this plan.
    pub fn has_captured(&self) -> bool {
        self.captured.is_some()
    }
    pub(super) fn captured(&self) -> &pbps_model::operation::Captured {
        static NONE: std::sync::OnceLock<pbps_model::operation::Captured> =
            std::sync::OnceLock::new();
        self.captured
            .as_deref()
            .unwrap_or_else(|| NONE.get_or_init(Default::default))
    }
    pub fn annotation_edges(&self) -> Result<Vec<super::Constraint>, String> {
        self.annotations
            .as_ref()
            .map_or_else(|| Ok(Vec::new()), |a| a.constraints(self))
    }

    pub fn changes(&self) -> &ChangeSet {
        &self.payload
    }
    pub fn origins(&self) -> &[pbps_model::operation::Origin] {
        &self.origins
    }
    pub fn logical(&self) -> usize {
        self.logical
    }
    pub fn proof(&self) -> &OrderingProof {
        &self.proof
    }

    pub(super) fn refresh(&mut self) {
        self.proof = OrderingProof::new(&self.payload, self.proof.edges().clone())
            .expect("a payload-only edit preserves the settled positions");
    }
    pub(super) fn invalidate(&mut self) {
        // This is an unsealed intermediate, not recertification. Structural
        // changes invalidate the preceding stage's positional proof; the next
        // existing settlement records only its own edges, never their union.
        self.proof = OrderingProof::new(&self.payload, Default::default()).unwrap();
    }
}
impl<S> std::ops::Deref for PlanningPlan<S> {
    type Target = ChangeSet;
    fn deref(&self) -> &ChangeSet {
        &self.payload
    }
}
impl<S, T> PartialEq<PlanningPlan<T>> for PlanningPlan<S> {
    fn eq(&self, other: &PlanningPlan<T>) -> bool {
        self.payload == other.payload
            && self.origins == other.origins
            && self.logical == other.logical
    }
}
impl<S> PartialEq<ChangeSet> for PlanningPlan<S> {
    fn eq(&self, other: &ChangeSet) -> bool {
        self.payload == *other
    }
}
impl<S> PartialEq<PlanningPlan<S>> for ChangeSet {
    fn eq(&self, other: &PlanningPlan<S>) -> bool {
        *self == other.payload
    }
}

/// Starts a logical planning input, granting no emission authority. External
/// draft copies can enter planning again, but must still take the complete
/// canonical route before execution; an empty settlement cannot certify them.
/// A copied rebuild part remains a draft even after settlement:
/// ```compile_fail
/// fn partial(copy: pbps_model::CopyTableRows, inputs: pbps_diff::order::finish::Inputs<'_>) {
///     let draft = pbps_diff::order::propose(pbps_model::ChangeSet {
///         changes: vec![pbps_model::PlannedChange::new(pbps_model::Change::Partition(pbps_model::PartitionChange::CopyTableRows(Box::new(copy))))],
///     });
///     use pbps_diff::order::finish;
///     let _ = finish::connected(draft, inputs, &pbps_dialect::MinimalDialect,
///         finish::Catalog { slots: None, membership: None, opening: None }, &[]);
/// }
/// ```
/// A model-owned root cannot impersonate a certified input:
/// ```compile_fail
/// fn recipe(recipe: pbps_model::BuildPartitionedIndex) {
///     let raw = pbps_diff::order::propose(pbps_model::ChangeSet {
///         changes: vec![pbps_model::PlannedChange::new(pbps_model::Change::Index(pbps_model::IndexChange::BuildPartitionedIndex(Box::new(recipe))))],
///     });
///     let _: pbps_diff::order::OrderedPlan<pbps_dialect::MinimalDialect> = raw;
/// }
/// ```
///
/// ```compile_fail
/// fn root(root: pbps_model::RebuildPartitionedTable) {
///     let _: pbps_diff::order::OrderedPlan<pbps_dialect::MinimalDialect> = root.into();
/// }
/// ```
/// Statistics parts cannot be emitted from a raw proposal:
/// ```compile_fail
/// fn partial<E>(analyze: pbps_model::AnalyzeTableTree, emitter: &E)
/// where E: pbps_dialect::lower::Lowering<Input = dyn pbps_diff::order::PlanView<pbps_dialect::MinimalDialect>> {
///     let draft = pbps_diff::order::propose(pbps_model::ChangeSet {
///         changes: vec![pbps_model::PlannedChange::new(pbps_model::Change::Partition(pbps_model::PartitionChange::AnalyzeTableTree(Box::new(analyze))))],
///     });
///     pbps_dialect::lower::lower_all(&draft as &dyn pbps_diff::order::PlanView<pbps_dialect::MinimalDialect>, emitter);
/// }
/// ```
/// The same emitter accepts a certified plan (positive control):
/// ```
/// fn approved<E>(plan: &pbps_diff::order::OrderedPlan<pbps_dialect::MinimalDialect>, emitter: &E)
/// where E: pbps_dialect::lower::Lowering<Input = dyn pbps_diff::order::PlanView<pbps_dialect::MinimalDialect>> {
///     pbps_dialect::lower::lower_all(plan as &dyn pbps_diff::order::PlanView<pbps_dialect::MinimalDialect>, emitter).unwrap();
/// }
/// ```
pub fn propose(payload: ChangeSet) -> PlanningPlan {
    let logical = payload.changes.len();
    let origins = (0..logical)
        .map(pbps_model::operation::Origin::Whole)
        .collect();
    let proof = OrderingProof::new(&payload, Default::default()).unwrap();
    PlanningPlan::new(payload, origins, logical, proof)
}

/// Moves an intermediate out of an adapter, preserving the old empty-on-error
/// behavior of mem::take without exposing a Default execution certificate.
pub fn take<S>(plan: &mut PlanningPlan<S>) -> PlanningPlan<S> {
    let empty = propose(ChangeSet::default());
    std::mem::replace(
        plan,
        PlanningPlan::new(empty.payload, empty.origins, empty.logical, empty.proof),
    )
}

/// A raw snapshot cannot enter settlement without starting new, non-executable
/// logical input, and its immutable intermediate cannot be edited in place.
///
/// ```compile_fail
/// fn raw(draft: pbps_model::ChangeSet) {
///     let _ = pbps_diff::order::Schedule::new(draft.changes.len()).settle(draft);
/// }
/// ```
/// ```compile_fail
/// fn mutate(plan: &mut pbps_diff::order::PlanningPlan) {
///     plan.changes.reverse();
/// }
/// ```
/// A plan whose complete canonical ordering route has finished.
/// Intermediate settlements never grant this execution authority.
///
/// The former public raw settlement could recertify an external reorder,
/// erasing the original constraints with an empty schedule (DEC-1959.5).
/// This external-consumer counterexample must remain a compiler error:
///
/// ```compile_fail
/// use pbps_diff::order::{OrderedPlan, PlanView, Schedule, propose};
/// fn recertify(ordered: &OrderedPlan<pbps_dialect::MinimalDialect>) {
///     let mut external_copy = ordered.changes().clone();
///     external_copy.changes.reverse();
///     let recertified = Schedule::new(external_copy.changes.len())
///         .settle(propose(external_copy)).unwrap().into_planning();
///     let _: &dyn PlanView<pbps_dialect::MinimalDialect> = &recertified;
/// }
/// ```
///
/// ```compile_fail
/// use pbps_diff::order::OrderedPlan;
/// let plan = OrderedPlan::new(todo!(), pbps_model::PlanMode::Transactional,
///                             &pbps_dialect::MinimalDialect);
/// ```
///
/// ```compile_fail
/// fn edit(plan: &mut pbps_diff::order::OrderedPlan<pbps_dialect::MinimalDialect>) {
///     plan.changes().changes.reverse();
/// }
/// ```
#[derive(Debug)]
pub struct OrderedPlan<D: ?Sized> {
    identities: pbps_model::operation::Operations,
    changes: ChangeSet,
    origins: Vec<pbps_model::operation::Origin>,
    proof: OrderingProof,
    mode: PlanMode,
    dialect: &'static str,
    // Invariance prevents erasing or substituting the checker type.
    brand: std::marker::PhantomData<fn(&D) -> &D>,
}

impl<D: ?Sized> Clone for OrderedPlan<D> {
    fn clone(&self) -> Self {
        Self {
            identities: self.identities.clone(),
            changes: self.changes.clone(),
            origins: self.origins.clone(),
            proof: self.proof.clone(),
            mode: self.mode,
            dialect: self.dialect,
            brand: std::marker::PhantomData,
        }
    }
}

impl<D: ?Sized> OrderedPlan<D> {
    // A singleton fixture has no inter-operation permutation. Its private
    // constructor stays under the same fixture gate as the public adapter.
    #[cfg(any(test, feature = "test-fixtures"))]
    pub(super) fn new(plan: PlanningPlan, mode: PlanMode, dialect: &D) -> Self
    where
        D: pbps_dialect::Dialect,
    {
        Self::from_planning(plan, mode, dialect)
    }

    pub(super) fn from_finished(
        plan: super::finish::FinishedPlan<D>,
        mode: PlanMode,
        dialect: &D,
    ) -> Self
    where
        D: pbps_dialect::Dialect,
    {
        Self::from_planning(plan.into_canonical(), mode, dialect)
    }

    fn from_planning<S>(plan: PlanningPlan<S>, mode: PlanMode, dialect: &D) -> Self
    where
        D: pbps_dialect::Dialect,
    {
        plan.boundaries
            .ensure(&plan)
            .expect("pending boundaries cannot enter a certified emitter");
        Self {
            identities: plan.identities.unwrap_or_else(|| {
                pbps_model::operation::Operations::expanded(
                    plan.logical,
                    plan.origins
                        .iter()
                        .cloned()
                        .zip(plan.payload.changes.iter().cloned()),
                    pbps_model::operation::ModuleEdits::InPlace,
                )
            }),
            changes: plan.payload,
            origins: plan.origins,
            proof: plan.proof,
            mode,
            dialect: dialect.name(),
            brand: std::marker::PhantomData,
        }
    }

    pub(super) fn dialect(&self) -> &'static str {
        self.dialect
    }

    pub fn changes(&self) -> &ChangeSet {
        &self.changes
    }

    pub fn mode(&self) -> PlanMode {
        self.mode
    }

    pub fn proof(&self) -> &OrderingProof {
        &self.proof
    }
    pub fn origins(&self) -> &[pbps_model::operation::Origin] {
        &self.origins
    }

    /// The same plan, in the same order, with every role it names under the
    /// name `mapping` gives it. Nothing else changes, so it grants nothing the
    /// plan did not: a rehearsal lowers it to run the roles' grants and policies
    /// on roles made for the run (#2379). The ordering proof is made again for
    /// the renamed changes from the same edges, since it commits to their text.
    pub fn under_role_names(
        &self,
        mapping: &pbps_model::role_mapping::RoleMapping,
    ) -> Result<Self, pbps_model::resolver::OrderError> {
        let changes = mapping.changes(&self.changes);
        let proof = OrderingProof::new(&changes, self.proof.edges().clone())?;
        Ok(Self {
            identities: self.identities.clone(),
            changes,
            origins: self.origins.clone(),
            proof,
            mode: self.mode,
            dialect: self.dialect,
            brand: std::marker::PhantomData,
        })
    }
}

impl<D: ?Sized> PlanPayload for OrderedPlan<D> {
    fn operations(&self) -> pbps_model::operation::Operations {
        self.identities.with_steps(&self.changes.changes)
    }
    fn changes(&self) -> &ChangeSet {
        &self.changes
    }
    fn mode(&self) -> PlanMode {
        self.mode
    }
}
impl<D: ?Sized> sealed::Sealed for OrderedPlan<D> {}
impl<D: ?Sized> PlanView<D> for OrderedPlan<D> {}

/// A single-operation fixture, available only in test builds or through the
/// non-default `test-fixtures` feature used by engine dev-dependencies.
#[cfg(any(test, feature = "test-fixtures"))]
pub fn singleton<D: pbps_dialect::Dialect + ?Sized>(
    change: pbps_model::PlannedChange,
    mode: PlanMode,
    dialect: &D,
) -> OrderedPlan<D> {
    let settled = super::Schedule::new(1)
        .settle(propose(ChangeSet {
            changes: vec![change],
        }))
        .expect("a single operation has no ordering cycle");
    OrderedPlan::new(settled.changes, mode, dialect)
}

/// No complete-route marker may carry a root or a partially expanded rewrite.
pub(super) fn reject_pending_rebuild(changes: &ChangeSet, expanded: bool) -> Result<(), String> {
    for planned in &changes.changes {
        if !expanded
            && let Some((operation, table)) = planned.change.pending_rebuild()
            && !matches!(
                planned.change,
                pbps_model::Change::Partition(
                    pbps_model::PartitionChange::RebuildPartitionedTable(_)
                )
            )
        {
            return Err(format!(
                "{operation} for `{}` requires a completed rebuild expansion",
                table.shown()
            ));
        }
        if let pbps_model::Change::Partition(
            pbps_model::PartitionChange::RebuildPartitionedTable(root),
        ) = &planned.change
        {
            let links = root.earlier.len() + 1;
            let composed = if links > 1 {
                format!(" composed over {links} approved links")
            } else {
                String::new()
            };
            return Err(format!(
                "blocking rewrite{composed} for `{}` requires connected expansion; run `pbps plan --db ...`",
                root.table.shown()
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::order::{Schedule, Source};
    use pbps_model::GrantChange;
    use pbps_model::ModuleChange;
    use pbps_model::RoleChange;
    use pbps_model::resolver::OrderReason;
    use pbps_model::{Change, PlannedChange};

    #[test]
    fn an_intermediate_keeps_the_exact_settled_sequence_and_proof() {
        let changes = ChangeSet {
            changes: ["before", "after"]
                .into_iter()
                .map(|name| {
                    PlannedChange::new(Change::Role(RoleChange::CreateRole {
                        uid: "r_aaaaaa".parse().unwrap(),
                        name: name.into(),
                    }))
                })
                .collect(),
        };
        let mut schedule = Schedule::new(2);
        schedule.edge(1, 0, Source::Effect, OrderReason::Structural);
        let ordered = schedule.settle(propose(changes)).unwrap().into_planning();
        ordered.proof().validate(ordered.changes()).unwrap();
        assert_eq!(ordered.changes().changes[0].change.subject(), "role after");
        let mut draft = ordered.changes().clone();
        draft.changes.reverse();
        assert_ne!(&draft, ordered.changes());
        assert_eq!(ordered.proof().edges().len(), 1);
    }
    /// A rehearsal lowers an ordered plan again under the run's role names:
    /// the roles are renamed, the order, the origins and the mode are what they
    /// were, and the ordering proof holds for the renamed changes. The plan it
    /// was made from is untouched.
    #[test]
    fn an_ordered_plan_can_be_renamed_in_its_roles_and_in_nothing_else() {
        let dialect = pbps_dialect::MinimalDialect;
        let create = |name: &str| {
            PlannedChange::new(Change::Role(RoleChange::CreateRole {
                uid: "r_aaaaaa".parse().unwrap(),
                name: name.into(),
            }))
        };
        let mut schedule = Schedule::new(2);
        schedule.edge(1, 0, Source::Effect, OrderReason::Structural);
        let ordered = schedule
            .settle(propose(ChangeSet {
                changes: vec![create("before"), create("after")],
            }))
            .unwrap()
            .into_planning();
        let plan = OrderedPlan::new(ordered, PlanMode::Staged, &dialect);
        let mapping = pbps_model::role_mapping::RoleMapping::generate(
            &[pbps_model::RoleName::from("after")],
            "run",
            "tok",
            |_| false,
        );
        let renamed = plan.under_role_names(&mapping).unwrap();
        let roles = |plan: &OrderedPlan<pbps_dialect::MinimalDialect>| {
            plan.changes()
                .changes
                .iter()
                .map(|c| c.change.subject())
                .collect::<Vec<_>>()
        };
        assert_eq!(roles(&renamed), ["role run_0_tok", "role before"]);
        assert_eq!(renamed.origins(), plan.origins());
        assert_eq!(renamed.mode(), PlanMode::Staged);
        assert_eq!(renamed.proof().edges(), plan.proof().edges());
        renamed.proof().validate(renamed.changes()).unwrap();
        // Negative: the proof commits to the text, so the old one does not
        // vouch for the renamed changes, and the original keeps its own.
        assert!(plan.proof().validate(renamed.changes()).is_err());
        assert_eq!(roles(&plan), ["role after", "role before"]);
        plan.proof().validate(plan.changes()).unwrap();
    }

    #[test]
    fn successive_settlements_preserve_sources_without_unioning_constraints() {
        use pbps_model::operation::Origin;
        let input = propose(ChangeSet {
            changes: ["a", "b", "c"]
                .into_iter()
                .map(|name| {
                    PlannedChange::new(Change::Role(RoleChange::CreateRole {
                        uid: pbps_model::Uid::derived(pbps_model::UidKind::Role, name, 0),
                        name: name.into(),
                    }))
                })
                .collect(),
        });
        let mut first = Schedule::new(3);
        first.edge(2, 0, Source::Effect, OrderReason::Structural);
        let first = first.settle(input).unwrap().into_planning();
        assert_eq!(
            first.origins(),
            &[Origin::Whole(1), Origin::Whole(2), Origin::Whole(0)]
        );
        let mut second = Schedule::new(3);
        second.edge(2, 0, Source::Lexical, OrderReason::Identity);
        let second = second.settle(first).unwrap().into_planning();
        assert_eq!(
            second.origins(),
            &[Origin::Whole(2), Origin::Whole(0), Origin::Whole(1)]
        );
        assert_eq!(second.logical(), 3);
        assert_eq!(second.proof().edges().len(), 1);
        assert_eq!(
            second.proof().edges().first().unwrap().reason,
            OrderReason::Identity
        );
        second.proof().validate(second.changes()).unwrap();
    }

    #[test]
    fn public_companions_rejoin_their_original_sources_after_settlement() {
        use pbps_model::operation::Origin;
        let id: pbps_model::ModuleId = "app.f()".parse().unwrap();
        let mut input = propose(ChangeSet {
            changes: vec![
                PlannedChange::new(Change::Module(ModuleChange::CreateModule {
                    id,
                    module: Box::new(pbps_model::Module {
                        kind: pbps_model::ModuleKind::Function,
                        definition: "() RETURNS integer LANGUAGE sql AS $$ SELECT 1 $$".into(),
                        description: None,
                        options: Default::default(),
                    }),
                })),
                PlannedChange::new(Change::Permission(GrantChange::PublicExecution {
                    routine: "app.f()".parse().unwrap(),
                    access: pbps_model::PublicAccess::Revoked,
                    origin: pbps_model::RoutineOrigin::Created,
                })),
                PlannedChange::new(Change::Role(RoleChange::CreateRole {
                    uid: "r_aaaaaa".parse().unwrap(),
                    name: "reader".into(),
                })),
            ],
        });
        let decisions = crate::order::take_public_execution(&mut input);
        let mut schedule = Schedule::new(2);
        schedule.edge(1, 0, Source::Effect, OrderReason::Structural);
        let mut input = schedule.settle(input).unwrap().into_planning();
        crate::order::settle_public_execution(&mut input, decisions);
        assert_eq!(
            input.origins(),
            &[Origin::Whole(2), Origin::Whole(0), Origin::Whole(1)]
        );
        assert_eq!(input.logical(), 3);
        assert!(matches!(
            &input.changes[2].change,
            Change::Permission(GrantChange::PublicExecution { .. })
        ));
        input.proof().validate(input.changes()).unwrap();
    }
}
