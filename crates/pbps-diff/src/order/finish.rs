//! The final stage for fresh deployment plans.

use crate::Side;
use pbps_dialect::{Dialect, slots::CatalogFacts};
use pbps_model::operation::{
    BindingReadError, MembershipCatalog, OpeningBindings, OperationId, Operations, OwnerError,
    PlanOwners, Snapshot,
};
use pbps_model::plan_names::{PlanNames, PlanNamesError};
use pbps_model::resolver::{OrderReason, OrderingProof};
use pbps_model::{Change, ChangeSet, Finding, ModuleDeps, PlanMode, Text};
use std::collections::BTreeSet;

pub use super::plan::{Standalone, StandaloneScheduled};
#[path = "finish/relax.rs"]
mod relax;
#[path = "finish/repair.rs"]
mod repair;
use super::schedule::{Constraint, Schedule};
use super::shadow::{self, Stage};
use super::slots;
use super::{
    Baseline, Because, CanonicalPlan, Checks, DiffPlan, Edge, OrderedPlan, PlanningPlan, Source,
};
use super::{lifetime, rebuild};

/// Select the standalone route before running the shared scheduler.
pub fn standalone(plan: DiffPlan) -> PlanningPlan<Standalone> {
    super::plan::state(plan)
}

/// The declaration facts for the final sequence. Capture travels with the plan.
#[derive(Clone, Copy)]
pub struct Inputs<'a> {
    pub before: Side<'a>,
    pub after: Side<'a>,
    pub modules: &'a ModuleDeps,
}

/// Optional observations from the connected catalog pass.
#[derive(Clone, Copy)]
pub struct Catalog<'a> {
    pub slots: Option<&'a CatalogFacts>,
    pub membership: Option<&'a MembershipCatalog>,
    /// Opening bindings the caller has already read, for the dialect's hook.
    pub opening: Option<&'a OpeningBindings>,
}

/// Positional facts established by the route before it hands off a fresh plan.
#[derive(Debug)]
pub enum Fence {
    /// These positions stay in order and no step crosses them.
    Region {
        name: &'static str,
        positions: Vec<usize>,
    },
    /// The accepted dependency still has to run forward.
    Leg {
        name: &'static str,
        before: usize,
        after: usize,
        reason: OrderReason,
    },
}

#[derive(Debug, thiserror::Error)]
pub enum FinishError {
    #[error("final order cannot read the name history: {0}")]
    NameHistory(PlanNamesError),
    #[error("final order cannot read effects for {step}: {cause}")]
    EffectOwner { step: String, cause: OwnerError },
    #[error("final order cannot read name slots for {step}: {cause}")]
    SlotOwner { step: String, cause: OwnerError },
    #[error("final order cannot project annotations: {0}")]
    Annotation(String),
    #[error("final order requires {before} before {after}: {reason}")]
    Backward {
        before: String,
        after: String,
        reason: String,
    },
    #[error("final order cannot be repaired because these steps wait on one another: {0}")]
    Cycle(String),
    #[error(
        "final order cannot be repaired because {fence} prevents putting {earlier} before {later}"
    )]
    FenceBlocked {
        fence: &'static str,
        earlier: String,
        later: String,
    },
    #[error("final order cannot read the {fence} fence: {detail}")]
    FenceEvidence { fence: &'static str, detail: String },
    #[error("final order cannot verify a repaired membership boundary: {0}")]
    Boundary(String),
    #[error("final order cannot satisfy {step}: {reason}")]
    Symbolic { step: String, reason: String },
    #[error("final order cannot replay: {0}")]
    Replay(String),
    #[error("final order cannot check opening bindings for {subject}: {cause}")]
    BindingRead {
        subject: String,
        #[source]
        cause: BindingReadError,
    },
    #[error("final order cannot satisfy a binding: {0}")]
    Lifetime(String),
    /// The search for another writer order ran out of its budget. It carries
    /// what was refused first.
    #[error("{0}; the search for another writer order stopped after {1} candidates")]
    Search(Box<FinishError>, usize),
    #[error("{0}")]
    PendingExpansion(String),
    #[error("{0}")]
    Rebuild(String),
}

/// An engine-branded plan that passed its route's final check.
///
/// ```compile_fail
/// use pbps_diff::order::{CanonicalPlan, finish::FinishedPlan};
/// use pbps_dialect::MinimalDialect;
/// fn forge(plan: CanonicalPlan<MinimalDialect>) -> FinishedPlan<MinimalDialect> {
///     FinishedPlan::new(plan)
/// }
/// ```
///
/// ```compile_fail
/// use pbps_diff::order::{CanonicalPlan, finish::FinishedPlan};
/// use pbps_dialect::MinimalDialect;
/// fn forge(plan: CanonicalPlan<MinimalDialect>) -> FinishedPlan<MinimalDialect> {
///     FinishedPlan { plan }
/// }
/// ```
///
/// ```compile_fail
/// use pbps_diff::order::{Schedule, finish::FinishedPlan};
/// use pbps_dialect::MinimalDialect;
/// fn reorder(plan: FinishedPlan<MinimalDialect>) -> FinishedPlan<MinimalDialect> {
///     Schedule::new(plan.changes().changes.len()).settle(plan).unwrap().into_planning()
/// }
/// ```
///
/// ```
/// use pbps_diff::order::{CanonicalPlan, OrderedPlan, finish};
/// use pbps_dialect::MinimalDialect;
/// fn for_target(plan: CanonicalPlan<MinimalDialect>, inputs: finish::Inputs<'_>,
///               catalog: finish::Catalog<'_>) -> OrderedPlan<MinimalDialect> {
///     finish::connected(plan, inputs, &MinimalDialect, catalog, &[]).unwrap()
///         .ordered(pbps_model::PlanMode::Transactional, &MinimalDialect)
/// }
/// ```
pub struct FinishedPlan<D: ?Sized> {
    plan: CanonicalPlan<D>,
}

impl<D: ?Sized> FinishedPlan<D> {
    fn new(plan: CanonicalPlan<D>) -> Self {
        Self { plan }
    }

    pub fn changes(&self) -> &ChangeSet {
        self.plan.changes()
    }

    pub fn proof(&self) -> &OrderingProof {
        self.plan.proof()
    }

    pub(super) fn into_canonical(self) -> CanonicalPlan<D> {
        self.plan
    }
}

impl<D: ?Sized> Clone for FinishedPlan<D> {
    fn clone(&self) -> Self {
        Self::new(self.plan.clone())
    }
}

impl<D: ?Sized> std::ops::Deref for FinishedPlan<D> {
    type Target = ChangeSet;

    fn deref(&self) -> &ChangeSet {
        self.changes()
    }
}

impl<D: Dialect + ?Sized> FinishedPlan<D> {
    pub fn ordered(self, mode: PlanMode, dialect: &D) -> OrderedPlan<D> {
        OrderedPlan::from_finished(self, mode, dialect)
    }
}

/// Finish a declaration build after the shared ordering passes.
///
/// ```compile_fail
/// use pbps_diff::order::{CanonicalPlan, finish};
/// use pbps_dialect::MinimalDialect;
/// fn misroute(plan: CanonicalPlan<MinimalDialect>, inputs: finish::Inputs<'_>) {
///     let _ = finish::offline(plan, inputs, &MinimalDialect);
/// }
/// ```
pub fn offline<D: Dialect + ?Sized>(
    plan: PlanningPlan<StandaloneScheduled<D>>,
    inputs: Inputs<'_>,
    dialect: &D,
) -> Result<FinishedPlan<D>, FinishError> {
    let plan = settle(
        plan,
        inputs,
        dialect,
        Stage::Offline,
        Catalog {
            slots: None,
            membership: None,
            opening: None,
        },
        &[],
    )?;
    Ok(FinishedPlan::new(super::plan::state(plan)))
}

/// Finish a connected plan after the last catalog ordering pass.
pub fn connected<D: Dialect + ?Sized>(
    plan: CanonicalPlan<D>,
    inputs: Inputs<'_>,
    dialect: &D,
    catalog: Catalog<'_>,
    fences: &[Fence],
) -> Result<FinishedPlan<D>, FinishError> {
    settle(plan, inputs, dialect, Stage::Final, catalog, fences).map(FinishedPlan::new)
}

/// Project the resolver's accepted legs before the connected sequence is settled.
pub fn resolver_fences<D: ?Sized>(
    original: &CanonicalPlan<D>,
    incoming: &CanonicalPlan<D>,
) -> Result<Vec<Fence>, FinishError> {
    const NAME: &str = "the resolver's retained order";
    Ok(
        super::resolver_remap::projected(original, incoming, subject)
            .map_err(|detail| FinishError::FenceEvidence {
                fence: NAME,
                detail,
            })?
            .into_iter()
            .map(|edge| Fence::Leg {
                name: NAME,
                before: edge.before,
                after: edge.after,
                reason: edge.reason,
            })
            .collect(),
    )
}

/// Verify the rebuild against its preparation and finish that sequence.
///
/// ```
/// use pbps_diff::order::{CanonicalPlan, finish, rebuild::{Input, Prepared}};
/// use pbps_dialect::MinimalDialect;
/// fn finish_rebuild(plan: CanonicalPlan<MinimalDialect>, input: &Input<'_>,
///                   prepared: &Prepared) -> Result<finish::FinishedPlan<MinimalDialect>, finish::FinishError> {
///     finish::rebuild(plan, input, prepared, &MinimalDialect)
/// }
/// ```
///
/// The dialect is the plan's own engine, as at the other entries. Another
/// engine's dialect cannot finish the plan:
///
/// ```compile_fail
/// use pbps_diff::order::{CanonicalPlan, finish, rebuild::{Input, Prepared}};
/// use pbps_dialect::{Dialect, MinimalDialect};
/// fn other_engine<D: Dialect>(plan: CanonicalPlan<D>, input: &Input<'_>, prepared: &Prepared) {
///     let _ = finish::rebuild(plan, input, prepared, &MinimalDialect);
/// }
/// ```
pub fn rebuild<D: Dialect>(
    plan: CanonicalPlan<D>,
    input: &rebuild::Input<'_>,
    prepared: &rebuild::Prepared,
    dialect: &D,
) -> Result<FinishedPlan<D>, FinishError> {
    rebuild::verify_plan(input, prepared, plan.changes(), dialect).map_err(FinishError::Rebuild)?;
    Ok(FinishedPlan::new(plan))
}

fn subject(change: &Change) -> String {
    Text::from(change.subject()).shown().to_string()
}

fn stated(source: Source) -> bool {
    match source {
        Source::Effect
        | Source::Binding
        | Source::Declared
        | Source::Annotation
        | Source::Catalog
        | Source::Execution
        | Source::Search => true,
        Source::Guess | Source::Inferred | Source::Lexical => false,
    }
}

fn label<S>(plan: &PlanningPlan<S>, at: usize) -> String {
    let id = plan.identities.as_ref().map_or_else(
        || format!("{at}.0"),
        |ids| ids.as_slice()[at].id().to_string(),
    );
    format!("step {id} ({})", subject(&plan.changes[at].change))
}

fn settle<S: Clone>(
    plan: PlanningPlan<S>,
    inputs: Inputs<'_>,
    dialect: &(impl Dialect + ?Sized),
    stage: Stage,
    catalog: Catalog<'_>,
    fences: &[Fence],
) -> Result<PlanningPlan<S>, FinishError> {
    for fence in fences {
        fence.validate(plan.changes.len())?;
    }
    // One value for both checks: the second must not read again.
    let mut evidence = lifetime::OpeningEvidence::new(catalog.opening);
    let Some(Repairable {
        schedule,
        legs,
        relaxation,
    }) = check(
        &plan,
        inputs,
        dialect,
        stage,
        catalog,
        fences,
        true,
        &mut evidence,
    )?
    else {
        return Ok(plan);
    };
    // The complete judgement of a reordered plan, the same for the repair and
    // for each relaxed candidate.
    let mut certify = |mut plan: PlanningPlan<S>| -> Result<PlanningPlan<S>, FinishError> {
        check(
            &plan,
            inputs,
            dialect,
            stage,
            catalog,
            &[],
            false,
            &mut evidence,
        )?;
        super::boundaries::replay(
            &mut plan,
            inputs.before,
            inputs.after,
            dialect,
            catalog.membership,
        )
        .and_then(|()| plan.boundaries.ensure(&plan))
        .map_err(FinishError::Boundary)?;
        Ok(plan)
    };
    match repair::apply(&schedule, &plan, fences, &legs, &schedule) {
        Ok(settled) => certify(settled.changes),
        Err(refused) => {
            // Built only for a cycle: a fence crossed without one is refused
            // as it stands (#3293).
            let cyclic = refused.circle.is_some();
            relax::search(
                *refused,
                relaxation
                    .as_ref()
                    .filter(|_| cyclic)
                    .map(|seed| seed.relaxation(&legs, inputs.modules)),
                &plan,
                &schedule,
                fences,
                &legs,
                certify,
            )
        }
    }
}

/// An order the final check found backward, as the repair takes it.
#[derive(Debug)]
pub(super) struct Repairable {
    schedule: Schedule,
    legs: BTreeSet<Edge>,
    /// `None` where no order may be relaxed.
    relaxation: Option<relax::Seed>,
}

/// The final schedule: `fixed` holds what no effect edge states, and a relaxed
/// candidate differs only in `edges`.
fn assemble<'a>(
    mut schedule: Schedule,
    edges: impl IntoIterator<Item = &'a Edge>,
    operations: &[pbps_model::operation::Operation],
    stage: Stage,
) -> Schedule {
    for edge in edges
        .into_iter()
        .filter(|edge| constrains(operations, edge, stage))
    {
        // The effect graph groups module declarations with annotations.
        // The strict final schedule can name them separately in a cycle.
        let source = if matches!(edge.because, Because::Declared) {
            Source::Declared
        } else {
            edge.source
        };
        schedule.edge(
            edge.before,
            edge.after,
            source,
            super::schedule::reason(edge, operations),
        );
    }
    schedule
}

/// Whether the final check holds the order to this edge.
fn constrains(operations: &[pbps_model::operation::Operation], edge: &Edge, stage: Stage) -> bool {
    stated(edge.source) && !shadow::catalog_release_waits(operations, edge, stage)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn check<S>(
    plan: &PlanningPlan<S>,
    inputs: Inputs<'_>,
    dialect: &(impl Dialect + ?Sized),
    stage: Stage,
    catalog: Catalog<'_>,
    fences: &[Fence],
    allow_repair: bool,
    evidence: &mut lifetime::OpeningEvidence<'_>,
) -> Result<Option<Repairable>, FinishError> {
    super::plan::reject_pending_rebuild(plan.changes(), false)
        .map_err(FinishError::PendingExpansion)?;
    let owners = PlanOwners::new(
        PlanNames::of(&plan.boundaries.names(plan).changes, inputs.after.ids)
            .map_err(FinishError::NameHistory)?,
        inputs.before.ids,
        inputs.after.ids,
    );
    let operations = if plan.boundaries.is_empty() {
        // The physical history is indexed by position. Write/write edges also
        // follow this view when no logical boundary contract owns their order.
        Operations::of_plan(&plan.changes)
    } else {
        plan.identities
            .as_ref()
            .expect("registered boundaries retain identities")
            .with_steps(&plan.changes)
    };
    let ops = operations.as_slice();
    let label = |at| label(plan, at);
    let at = |id: OperationId| {
        ops.iter()
            .position(|op| op.id() == id)
            .expect("this finding belongs to the analysed sequence")
    };
    let backward = |before, after, reason| FinishError::Backward {
        before: label(before),
        after: label(after),
        reason,
    };
    let (annotations, lines) = plan
        .annotations
        .as_ref()
        .map_or_else(|| Ok(Default::default()), |contract| contract.stated(plan))
        .map_err(FinishError::Annotation)?;
    let before = Snapshot {
        schema: inputs.before.schema,
        ids: inputs.before.ids,
    };
    let after = Snapshot {
        schema: inputs.after.schema,
        ids: inputs.after.ids,
    };
    let baseline_error = |cause: OwnerError| FinishError::EffectOwner {
        step: "the opening snapshot".into(),
        cause,
    };
    let baseline = Baseline::of(before, &owners).map_err(baseline_error)?;
    let analysis = shadow::analyse_planning(
        &operations,
        &owners,
        before,
        after,
        dialect,
        catalog.slots,
        catalog.membership,
        plan,
        &annotations,
    )
    .map_err(baseline_error)?;
    let effects = analysis
        .effects()
        .map_err(|unread| FinishError::EffectOwner {
            step: label(at(unread.id)),
            cause: unread.error.clone(),
        })?;
    let mut baseline = baseline.with_symbolic(analysis.symbolic.clone());
    if let Some(opening) = evidence
        .read(dialect, ops, effects, before, after, &owners)
        .map_err(|cause| FinishError::BindingRead {
            subject: "the opening snapshot".into(),
            cause,
        })?
    {
        baseline = baseline.with_opening_bindings(opening, [before.ids, after.ids]);
    }
    let lifetime_error = |problem: &super::LifetimeProblem| {
        if let lifetime::Problem::Read(subject, cause) = problem.kind.as_ref() {
            FinishError::BindingRead {
                subject: format!("{} at {}", lifetime::version(subject), label(problem.at)),
                cause: cause.clone(),
            }
        } else {
            FinishError::Lifetime(problem.describe(label))
        }
    };
    let facts = lifetime::FactIndex::of(effects, &baseline);
    let graph = super::edges::graph_indexed(
        ops,
        effects,
        &baseline,
        inputs.modules,
        Checks::ALL,
        &facts,
        None,
    );
    if let Some(problem) = graph.symbolic_unmet.first() {
        let obligation = super::schedule::symbolic_obligation(problem, ops);
        return Err(FinishError::Symbolic {
            step: label(obligation.operation),
            reason: obligation.refusal,
        });
    }
    if let Some(problem) = &graph.binding_problem {
        return Err(lifetime_error(problem));
    }
    // This check alone takes the lifetime legs as constraints (DEC-2993.13).
    let stated_edges = graph
        .edges
        .iter()
        .chain(&graph.hints)
        .filter(|edge| constrains(ops, edge, stage));
    let slots = slots::analyse(ops, &owners, before, dialect);
    let handovers = allow_repair.then(|| slots::stated_handovers(&slots, catalog.slots));
    let slot_owner = || {
        if let Some((id, cause)) = slots.effects_with_unread().1.unowned.first() {
            return Err(FinishError::SlotOwner {
                step: label(at(*id)),
                cause: cause.clone(),
            });
        }
        Ok(())
    };
    let catalog_owner = |cause| FinishError::SlotOwner {
        step: "the name replay's opening snapshot or catalog".into(),
        cause,
    };
    if let Some(handovers) = handovers
        && (stated_edges.clone().any(|edge| edge.before >= edge.after)
            || annotations
                .iter()
                .any(|edge| stated(edge.source) && edge.before >= edge.after)
            || handovers.iter().any(|edge| edge.before >= edge.after)
            || fences.iter().any(Fence::backward))
    {
        slot_owner()?;
        // The catalog's occupants that a step carries away are handovers the
        // replay checks; the repair has to keep them, or it can choose an
        // order the replay then refuses while a valid one exists.
        let carried = match catalog.slots {
            Some(facts) => {
                slots::carried(ops, facts, &owners, before, dialect).map_err(catalog_owner)?
            }
            None => Vec::new(),
        };
        let mut fixed = Schedule::new(ops.len());
        fixed.final_order(lines);
        for edge in annotations.iter().filter(|edge| stated(edge.source)) {
            fixed.edge(edge.before, edge.after, edge.source, edge.reason);
        }
        slots::schedule(&mut fixed, &handovers);
        slots::schedule(&mut fixed, &slots::edges(&slots, catalog.slots, &carried));
        // Symbolic chains are bound from the by-id order before the repair, so
        // a plan that has them keeps that order (DEC-3250.1, #3275). Without a
        // lifetime leg there is nothing to relax for.
        let searchable = plan.boundaries.is_empty()
            && !graph.hints.is_empty()
            && effects.iter().all(|fx| fx.symbolic.is_empty());
        // The fixed schedule is copied only for a search that reuses it.
        let (fixed, kept) = if searchable {
            (fixed.clone(), Some(fixed))
        } else {
            (fixed, None)
        };
        let schedule = assemble(fixed, graph.edges.iter().chain(&graph.hints), ops, stage);
        // Moved, not copied: the search is built from it only if the repair
        // refuses a cycle (#3293).
        let relaxation = kept.map(|fixed| relax::Seed {
            fixed,
            edges: graph.edges,
            operations,
            analysis,
            baseline,
            stage,
        });
        return Ok(Some(Repairable {
            schedule,
            legs: graph.hints,
            relaxation,
        }));
    }
    for edge in stated_edges {
        if edge.before >= edge.after {
            let reason = match &edge.because {
                Because::Declared => {
                    format!("depends_on names {}", subject(ops[edge.before].change()))
                }
                // "The first" is the step the refusal names first. A key has
                // no plain rendering, so the two labels name the objects.
                Because::RowSecurity => "the second's row security setup follows the first".into(),
                Because::Boundary(_) => "a membership boundary separates them".into(),
                Because::Restores(_) => {
                    "the second restores a value after the first writes it".into()
                }
                Because::Creates(_) => "the first creates what the second requires".into(),
                Because::Rewrites(_) => "the first rewrites what the second requires".into(),
                Because::BeforeRewrite(_) => {
                    "the first releases what would block the second's rewrite".into()
                }
                Because::Removes(_) => "the second removes what the first requires".into(),
                Because::Frees(_) => "the first removes what the second needs gone".into(),
                Because::Precedes(_) => "the first needs gone what the second brings back".into(),
                Because::Writes(_) => "the first writes the values the second reads".into(),
                Because::WriteWrite(_) => {
                    "both write the same thing and keep their base order".into()
                }
                Because::Replaces(_) => "the first ends what the second replaces".into(),
                Because::VersionSpan(_)
                | Because::NeedsVersion(_)
                | Because::ReadsVersion(_)
                | Because::InstallsBinding(_)
                | Because::BindingBeforeRelease(_)
                | Because::ReleasesConsumerBinding(_)
                | Because::ReleasesBinding(_)
                | Because::ReleasesBeforeReinstall(_) => {
                    edge.because.explain_binding().expect("a binding reason")
                }
            };
            return Err(backward(edge.before, edge.after, reason));
        }
    }
    for edge in annotations {
        if edge.before >= edge.after && stated(edge.source) {
            let reason = lines.get(&(edge.before, edge.after)).map_or_else(
                || {
                    format!(
                        "declared dependency on {}",
                        subject(ops[edge.before].change())
                    )
                },
                |lines| lines.iter().cloned().collect::<Vec<_>>().join(", "),
            );
            return Err(backward(edge.before, edge.after, reason));
        }
    }

    let name = |id| label(at(id));
    let replay = super::verify::replay(ops, effects, &baseline, Checks::ALL);
    if let Some(reason) = shadow::judge_effects(ops, &graph, &replay, stage, name).first_failure() {
        return Err(FinishError::Replay(reason));
    }
    if let Some(facts) = facts.map_err(|problem| lifetime_error(&problem))? {
        facts.replay().map_err(|problem| lifetime_error(&problem))?;
    }
    slot_owner()?;
    let names = shadow::judge_slot_rows(
        ops,
        &slots,
        &owners,
        before,
        dialect,
        catalog.slots,
        stage,
        // The stage reads the verdict alone; a comparison no fact answers
        // fails nothing (DEC-1964.2).
        slots::Unknowns::Dropped,
        name,
    )
    .map_err(catalog_owner)?;
    if let Some(reason) = names.first_failure() {
        return Err(FinishError::Replay(reason));
    }
    Ok(None)
}

/// Append findings to the reviewed payload while keeping every step at its position.
pub fn record_findings<D: ?Sized>(
    mut plan: FinishedPlan<D>,
    findings: &[(usize, Finding)],
) -> FinishedPlan<D> {
    super::writebacks::findings(&mut plan.plan, findings);
    plan
}

/// Remap resolver evidence and operation IDs while keeping every step at its position.
pub fn remap_resolver<D: ?Sized>(
    before: &CanonicalPlan<D>,
    plan: FinishedPlan<D>,
    describe: impl Fn(&Change) -> String,
) -> Result<FinishedPlan<D>, String> {
    super::resolver_remap::finish(before, plan.plan, describe).map(FinishedPlan::new)
}

/// Carry a fixture's intermediate order to the conversion without another observation.
#[cfg(any(test, feature = "test-fixtures"))]
pub fn finish_fixture<D: Dialect + ?Sized>(plan: CanonicalPlan<D>) -> FinishedPlan<D> {
    FinishedPlan::new(plan)
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::order::{Schedule, Source, propose};
    use pbps_dialect::MinimalDialect;
    use pbps_model::finding::Severity;
    use pbps_model::operation::{
        Binding, BindingRead, Effects, Facet, Incarnation, Lifetime, ObjectKey, Version,
    };
    use pbps_model::resolver::OrderReason;
    use pbps_model::{PlannedChange, RoleChange};
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn changes() -> ChangeSet {
        ChangeSet {
            changes: [("r_aaaaaa", "reader"), ("r_aaaaab", "writer")]
                .into_iter()
                .map(|(uid, name)| {
                    PlannedChange::new(Change::Role(RoleChange::CreateRole {
                        uid: uid.parse().unwrap(),
                        name: name.into(),
                    }))
                })
                .collect(),
        }
    }

    #[test]
    fn final_stage_preserves_order_ids_and_bytes_without_lifetime_facts() {
        let captured = pbps_model::operation::Captured {
            before: [("app.retained".parse().unwrap(), Default::default())].into(),
            ..Default::default()
        };
        let operations = Operations::of_plan(&changes().changes);
        let mut schedule = Schedule::new(2);
        schedule.edge(0, 1, Source::Execution, OrderReason::Structural);
        let mut intermediate = super::super::plan::state(
            schedule
                .settle(propose(changes()).with_captured(&captured))
                .unwrap()
                .changes,
        );
        intermediate.identities = Some(operations.clone());
        let before = intermediate.changes().clone();
        let proof = intermediate.proof().clone();
        let origins = intermediate.origins().to_vec();
        let side = Side {
            schema: &Default::default(),
            ids: &Default::default(),
        };
        let mut ids = pbps_model::IdsFile::default();
        ids.roles
            .insert("r_aaaaaa".parse().unwrap(), "reader".into());
        ids.roles
            .insert("r_aaaaab".parse().unwrap(), "writer".into());
        let after = Side { ids: &ids, ..side };
        let dialect = ExpressionFacts { emits: false };
        let finished = offline(
            intermediate,
            Inputs {
                before: side,
                after,
                modules: &Default::default(),
            },
            &dialect,
        )
        .unwrap();
        assert_eq!(finished.changes(), &before);
        assert_eq!(finished.plan.captured(), &captured);
        assert_eq!(finished.plan.identities.as_ref(), Some(&operations));
        let ordered = finished.ordered(PlanMode::Transactional, &dialect);
        assert_eq!(ordered.changes(), &before);
        assert_eq!(ordered.proof(), &proof);
        assert_eq!(ordered.origins(), origins);
        assert_eq!(
            serde_json::to_vec(ordered.changes()).unwrap(),
            serde_json::to_vec(&before).unwrap()
        );

        let mut reversed = before.clone();
        reversed.changes.reverse();
        assert_ne!(reversed, before);
        assert_eq!(
            ordered.proof().validate(&reversed),
            Err(pbps_model::resolver::OrderError::Changed)
        );
    }

    #[test]
    fn final_stage_refuses_a_role_history_without_its_final_identity() {
        let side = Side {
            schema: &Default::default(),
            ids: &Default::default(),
        };
        let error = offline(
            super::super::plan::state(propose(changes())),
            Inputs {
                before: side,
                after: side,
                modules: &Default::default(),
            },
            &MinimalDialect,
        )
        .err()
        .expect("the missing final role identities refuse");
        assert!(matches!(error, FinishError::NameHistory(_)));
        assert!(error.to_string().contains("role"));
    }

    fn backward_views() -> (ChangeSet, ModuleDeps) {
        use pbps_model::ModuleId;
        let provider: ModuleId = "app.provider".parse().unwrap();
        let consumer: ModuleId = "app.consumer".parse().unwrap();
        let modules = ModuleDeps::from([(consumer, [provider].into_iter().collect())]);
        (views(&["consumer", "provider"]), modules)
    }

    pub(in crate::order) fn views(names: &[&str]) -> ChangeSet {
        use pbps_model::{Module, ModuleChange, ModuleId, ModuleKind};
        ChangeSet {
            changes: names
                .iter()
                .map(|name| format!("app.{name}").parse::<ModuleId>().unwrap())
                .map(|id| {
                    PlannedChange::new(Change::Module(ModuleChange::CreateModule {
                        id,
                        module: Box::new(Module {
                            kind: ModuleKind::View,
                            description: None,
                            definition: "SELECT 'body sentinel'".into(),
                            options: Default::default(),
                        }),
                    }))
                })
                .collect(),
        }
    }

    #[test]
    fn every_catalog_evidence_combination_checks_a_backward_stated_edge() {
        use pbps_dialect::slots::{Namespace, SlotKey};
        let (changes, modules) = backward_views();
        let side = Side {
            schema: &Default::default(),
            ids: &Default::default(),
        };
        let plan = super::super::plan::canonical(propose(changes), &MinimalDialect).unwrap();
        let empty_slots = CatalogFacts::default();
        let filled_slots = CatalogFacts {
            compared: [SlotKey {
                namespace: Namespace::Relations("app".into()),
                name: "provider".into(),
            }]
            .into_iter()
            .collect(),
            ..Default::default()
        };
        let empty_membership = MembershipCatalog::default();
        let filled_membership = MembershipCatalog {
            columns: [(
                "app.t"
                    .parse::<pbps_model::TableName>()
                    .unwrap()
                    .column("n"),
                Default::default(),
            )]
            .into_iter()
            .collect(),
        };
        for slots in [None, Some(&empty_slots), Some(&filled_slots)] {
            for membership in [None, Some(&empty_membership), Some(&filled_membership)] {
                let error = check(
                    &plan,
                    Inputs {
                        before: side,
                        after: side,
                        modules: &modules,
                    },
                    &MinimalDialect,
                    Stage::Final,
                    Catalog {
                        slots,
                        membership,
                        opening: None,
                    },
                    &[],
                    false,
                    &mut Default::default(),
                )
                .expect_err("the catalog evidence cannot bypass the final check");
                assert!(matches!(error, FinishError::Backward { .. }));
                let message = error.to_string();
                for detail in [
                    "step 1.0 (app.provider)",
                    "step 0.0 (app.consumer)",
                    "depends_on names app.provider",
                ] {
                    assert!(message.contains(detail), "{message}");
                }
                assert!(!message.contains("body sentinel"), "{message}");
            }
        }
    }

    fn connected_views(
        changes: ChangeSet,
        modules: &ModuleDeps,
        fences: &[Fence],
    ) -> Result<FinishedPlan<MinimalDialect>, FinishError> {
        let side = Side {
            schema: &Default::default(),
            ids: &Default::default(),
        };
        let plan = super::super::plan::canonical(propose(changes), &MinimalDialect).unwrap();
        connected(
            plan,
            Inputs {
                before: side,
                after: side,
                modules,
            },
            &MinimalDialect,
            Catalog {
                slots: None,
                membership: None,
                opening: None,
            },
            fences,
        )
    }

    #[test]
    fn connected_finish_repairs_the_backward_declared_module_leg() {
        let (changes, modules) = backward_views();
        let done = connected_views(changes, &modules, &[]).unwrap();
        assert_eq!(done.changes(), &views(&["provider", "consumer"]));
        assert_eq!(
            done.plan.origins(),
            &[
                pbps_model::operation::Origin::Whole(1),
                pbps_model::operation::Origin::Whole(0)
            ]
        );
    }

    #[test]
    fn a_backward_stated_leg_moves_its_dependents_and_preserves_other_steps() {
        let modules = ModuleDeps::from([
            (
                "app.consumer".parse().unwrap(),
                ["app.provider".parse().unwrap()].into_iter().collect(),
            ),
            (
                "app.downstream".parse().unwrap(),
                ["app.consumer".parse().unwrap()].into_iter().collect(),
            ),
            (
                "app.provider".parse().unwrap(),
                ["app.prerequisite".parse().unwrap()].into_iter().collect(),
            ),
        ]);
        let names = [
            "prerequisite",
            "consumer",
            "retained_a",
            "downstream",
            "retained_b",
            "provider",
        ];
        let mut changes = views(&names);
        let note = Finding::new("test.note", Severity::Warning, "a retained report", None);
        changes.changes[1].findings.push(note.clone());
        let done = connected_views(changes, &modules, &[]).unwrap();
        let mut expected = views(&[
            "prerequisite",
            "retained_a",
            "retained_b",
            "provider",
            "consumer",
            "downstream",
        ]);
        expected.changes[4].findings.push(note);
        assert_eq!(done.changes(), &expected);
        assert!(
            done.proof()
                .edges()
                .iter()
                .any(|edge| (edge.before, edge.after) == (0, 3))
        );
        assert!(
            done.proof()
                .edges()
                .iter()
                .any(|edge| (edge.before, edge.after) == (1, 2))
        );
        let ids = done.plan.identities.as_ref().unwrap();
        assert_eq!(
            ids.iter().map(|op| op.id().source()).collect::<Vec<_>>(),
            [0, 2, 4, 5, 1, 3]
        );
        let side = Side {
            schema: &Default::default(),
            ids: &Default::default(),
        };
        assert!(
            check(
                &done.plan,
                Inputs {
                    before: side,
                    after: side,
                    modules: &modules
                },
                &MinimalDialect,
                Stage::Final,
                Catalog {
                    slots: None,
                    membership: None,
                    opening: None
                },
                &[],
                false,
                &mut Default::default()
            )
            .unwrap()
            .is_none()
        );
    }

    #[test]
    fn a_stated_cycle_refuses_even_when_every_leg_is_declared() {
        let (changes, mut modules) = backward_views();
        modules.insert(
            "app.provider".parse().unwrap(),
            ["app.consumer".parse().unwrap()].into_iter().collect(),
        );
        let error = connected_views(changes, &modules, &[]).err().unwrap();
        assert!(matches!(error, FinishError::Cycle(_)));
        let message = error.to_string();
        for text in [
            "wait on one another",
            "step 0.0 (app.consumer)",
            "step 1.0 (app.provider)",
            "declares a dependency",
        ] {
            assert!(message.contains(text), "{message}");
        }
    }

    #[test]
    fn the_postgresql_catalog_passes_fence_refuses_a_crossing_by_name() {
        let (_, modules) = backward_views();
        let changes = views(&["consumer", "other", "provider"]);
        let fences = [Fence::Region {
            name: "the PostgreSQL catalog passes",
            positions: vec![0, 1, 2],
        }];
        let error = connected_views(changes.clone(), &modules, &fences)
            .err()
            .unwrap();
        assert!(matches!(error, FinishError::FenceBlocked { .. }));
        let message = error.to_string();
        for text in [
            "the PostgreSQL catalog passes",
            "step 2.0 (app.provider)",
            "step 0.0 (app.consumer)",
        ] {
            assert!(message.contains(text), "{message}");
        }
        assert_eq!(
            connected_views(changes, &modules, &[]).unwrap().changes(),
            &views(&["other", "provider", "consumer"])
        );

        let gap = [Fence::Region {
            name: "a checked region",
            positions: vec![0, 3],
        }];
        assert_eq!(
            connected_views(
                views(&["first", "consumer", "provider", "last"]),
                &modules,
                &gap
            )
            .unwrap()
            .changes(),
            &views(&["first", "provider", "consumer", "last"])
        );
    }

    #[test]
    fn a_fenced_leg_stays_forward_during_repair() {
        let (changes, modules) = backward_views();
        let fences = [Fence::Leg {
            name: "the resolver's retained order",
            before: 0,
            after: 1,
            reason: OrderReason::Binding,
        }];
        let error = connected_views(changes.clone(), &modules, &fences)
            .err()
            .unwrap();
        assert!(matches!(error, FinishError::FenceBlocked { .. }));
        assert!(error.to_string().contains("the resolver's retained order"));
        assert!(connected_views(changes, &modules, &[]).is_ok());
    }

    struct ExpressionFacts {
        emits: bool,
    }

    impl Dialect for ExpressionFacts {
        fn name(&self) -> &'static str {
            "expression facts fixture"
        }
        fn engine_effects(
            &self,
            op: &pbps_model::operation::Operation,
            _owners: &dyn pbps_model::operation::Owners,
            _before: Snapshot<'_>,
            _after: Snapshot<'_>,
            _catalog: Option<&CatalogFacts>,
            _captured: &pbps_model::operation::Captured,
        ) -> Result<pbps_model::operation::Effects, OwnerError> {
            if !self.emits {
                return Ok(Default::default());
            }
            let shape = Version {
                object: ObjectKey::Module("app.provider".parse().unwrap()),
                facet: Facet::Shape,
                incarnation: Incarnation::Final,
            };
            let fact = if matches!(op.change(), Change::Module(pbps_model::ModuleChange::CreateModule { id, .. }) if id == &"app.provider".parse().unwrap())
            {
                Lifetime::Starts(shape)
            } else {
                Lifetime::Needs(shape)
            };
            Ok(pbps_model::operation::Effects {
                lifetimes: vec![fact],
                ..Default::default()
            })
        }
        fn opening_bindings(
            &self,
            _operations: &[pbps_model::operation::Operation],
            _before: Snapshot<'_>,
            _after: Snapshot<'_>,
            _owners: &dyn pbps_model::operation::Owners,
            evidence: Option<&pbps_model::operation::OpeningBindings>,
        ) -> Result<pbps_model::operation::OpeningBindings, BindingReadError> {
            assert!(self.emits, "opening bindings require a lifetime fact");
            Ok(evidence.cloned().unwrap_or_default())
        }

        pbps_dialect::answers_of!(
            pbps_dialect::MinimalDialect =>
            normalize_type, type_change_risk, fold_ident, quote_ident, lexicon, validate_table,
            intermediate_tables, transaction_framing, probe_framing, implied_grants,
            retype_dependents, enum_rebuild_dependents, recollate_dependents,
            nullability_dependents, foreign_key_types_compatible, holds_descriptions,
            records_conversions, type_change_needs_using, collation_change_risk,
            generated_table_parts, creation_inline, scratch_text_edges_are_guesses,
            generation_column_names, generation_table_name_only, validate_module,
            trigger_table_is_in_text, shares_namespace_with_tables,
            trigger_names_are_database_wide, overloads, relations_have_row_types,
            indexes_share_namespace_with_tables, constraints_share_namespace_with_tables,
            keys_claim_index_name, generated_constraint_names, implicit_relation_names,
            unnamed_primary_key_name, identity_sequence_name, companion_type_names,
            declares_a_constraint, clones_to_partitions, implicit_relation_fallbacks,
            bare_name_rank, rebound_modules, schema_bound_teardown, stale_names,
            ungates_a_restated_trigger, manages_roles, changes_numbering,
            refuses_dropping_last_column, module_edit, alters_modules_in_place,
            rebuilds_tables, needs_table_rebuild, rebuild_performs, rebuild_heads, binds_foreign_keys_to_an_index,
            has_extensions, manages_row_security, puts_checks_back_unvalidated,
            has_cross_database_dependencies, names_relations_in_literals, filter_binds_expression,
            compares_names_exactly, expression_reads, symbolic_effects, symbolic_facts,
            creates_public_executable_routines, validate_role, validate_partition,
            intermediate_types, preflight, partition_meetings, batch_separator, session_pins,
            reads_back_at_default, declaration_notes, deprecated_types,
            partition_copy_retry, partition_copy_names, unnamed_default_class,
            replaces_proven_modules, retype_stored, rowid_column, resolved_by_name,
        );
    }

    #[test]
    fn final_order_repairs_a_stated_lifetime_leg_only_inside_the_fence() {
        let changes = views(&["consumer", "provider"]);
        let side = Side {
            schema: &Default::default(),
            ids: &Default::default(),
        };
        let inputs = Inputs {
            before: side,
            after: side,
            modules: &Default::default(),
        };
        let catalog = Catalog {
            slots: None,
            membership: None,
            opening: None,
        };
        let dialect = ExpressionFacts { emits: true };
        let plan = super::super::plan::canonical(propose(changes.clone()), &dialect).unwrap();
        let fence = Fence::Region {
            name: "the PostgreSQL catalog passes",
            positions: vec![0, 1],
        };
        let error = connected(plan.clone(), inputs, &dialect, catalog, &[fence])
            .err()
            .unwrap();
        assert!(matches!(error, FinishError::FenceBlocked { .. }));
        let message = error.to_string();
        assert!(
            message.contains("app.consumer") && message.contains("app.provider"),
            "{message}"
        );
        let repaired = connected(plan, inputs, &dialect, catalog, &[]).unwrap();
        assert_eq!(
            repaired.changes().changes,
            [changes.changes[1].clone(), changes.changes[0].clone()]
        );
    }

    #[test]
    fn the_debug_observer_accepts_a_backward_lifetime_fact() {
        let changes = views(&["consumer", "provider"]);
        let side = Side {
            schema: &Default::default(),
            ids: &Default::default(),
        };
        // It panics in a debug build if a pass before the final one fails the
        // order. Only the final stage may, and this order it can repair.
        super::super::shadow::observe_plan(
            side,
            side,
            &ExpressionFacts { emits: true },
            &Default::default(),
            &changes,
        );
    }

    /// States the effects of the step that creates each named view, and counts
    /// the opening reads. Its bindings come from the default hook, so only
    /// supplied evidence answers.
    #[derive(Default)]
    pub(in crate::order) struct Stated {
        pub(in crate::order) steps: Vec<(&'static str, Effects)>,
        pub(in crate::order) declared: ModuleDeps,
        pub(in crate::order) reads: AtomicUsize,
    }

    impl Dialect for Stated {
        fn name(&self) -> &'static str {
            "stated lifetimes fixture"
        }
        fn engine_effects(
            &self,
            op: &pbps_model::operation::Operation,
            _owners: &dyn pbps_model::operation::Owners,
            _before: Snapshot<'_>,
            _after: Snapshot<'_>,
            _catalog: Option<&CatalogFacts>,
            _captured: &pbps_model::operation::Captured,
        ) -> Result<Effects, OwnerError> {
            let found = self.steps.iter().find(|(name, _)| {
                matches!(
                    op.change(),
                    Change::Module(pbps_model::ModuleChange::CreateModule { id, .. })
                        if *id == format!("app.{name}").parse().unwrap()
                )
            });
            Ok(found.map(|(_, fx)| fx.clone()).unwrap_or_default())
        }
        fn opening_bindings(
            &self,
            operations: &[pbps_model::operation::Operation],
            before: Snapshot<'_>,
            after: Snapshot<'_>,
            owners: &dyn pbps_model::operation::Owners,
            evidence: Option<&OpeningBindings>,
        ) -> Result<OpeningBindings, BindingReadError> {
            self.reads.fetch_add(1, Ordering::Relaxed);
            MinimalDialect.opening_bindings(operations, before, after, owners, evidence)
        }

        pbps_dialect::answers_of!(
            pbps_dialect::MinimalDialect =>
            normalize_type, type_change_risk, fold_ident, quote_ident, lexicon, validate_table,
            intermediate_tables, transaction_framing, probe_framing, implied_grants,
            retype_dependents, enum_rebuild_dependents, recollate_dependents,
            nullability_dependents, foreign_key_types_compatible, holds_descriptions,
            records_conversions, type_change_needs_using, collation_change_risk,
            generated_table_parts, creation_inline, scratch_text_edges_are_guesses,
            generation_column_names, generation_table_name_only, validate_module,
            trigger_table_is_in_text, shares_namespace_with_tables,
            trigger_names_are_database_wide, overloads, relations_have_row_types,
            indexes_share_namespace_with_tables, constraints_share_namespace_with_tables,
            keys_claim_index_name, generated_constraint_names, implicit_relation_names,
            unnamed_primary_key_name, identity_sequence_name, companion_type_names,
            declares_a_constraint, clones_to_partitions, implicit_relation_fallbacks,
            bare_name_rank, rebound_modules, schema_bound_teardown, stale_names,
            ungates_a_restated_trigger, manages_roles, changes_numbering,
            refuses_dropping_last_column, module_edit, alters_modules_in_place,
            rebuilds_tables, needs_table_rebuild, rebuild_performs, rebuild_heads, binds_foreign_keys_to_an_index,
            has_extensions, manages_row_security, puts_checks_back_unvalidated,
            has_cross_database_dependencies, names_relations_in_literals, filter_binds_expression,
            compares_names_exactly, expression_reads, symbolic_effects, symbolic_facts,
            creates_public_executable_routines, validate_role, validate_partition,
            intermediate_types, preflight, partition_meetings, batch_separator, session_pins,
            reads_back_at_default, declaration_notes, deprecated_types,
            partition_copy_retry, partition_copy_names, unnamed_default_class,
            replaces_proven_modules, retype_stored, rowid_column, resolved_by_name,
        );
    }

    impl Stated {
        fn reads(&self) -> usize {
            self.reads.swap(0, Ordering::Relaxed)
        }

        pub(in crate::order) fn finish(
            &self,
            names: &[&str],
            opening: Option<&OpeningBindings>,
        ) -> Result<ChangeSet, FinishError> {
            self.finish_behind(names, opening, &[])
                .map(|done| done.changes().clone())
        }

        /// Finishes the plan that creates `views`, over a baseline holding the
        /// standing views `app.reader` and `app.input`.
        pub(in crate::order) fn finish_behind(
            &self,
            names: &[&str],
            opening: Option<&OpeningBindings>,
            fences: &[Fence],
        ) -> Result<FinishedPlan<Stated>, FinishError> {
            let mut schema = pbps_model::Schema::default();
            for name in ["app.reader", "app.input"] {
                let standing = views(&["standing"]).changes.remove(0).change;
                let Change::Module(pbps_model::ModuleChange::CreateModule { module, .. }) =
                    standing
                else {
                    unreachable!()
                };
                schema.modules.insert(name.parse().unwrap(), *module);
            }
            let side = Side {
                schema: &schema,
                ids: &Default::default(),
            };
            let inputs = Inputs {
                before: side,
                after: side,
                modules: &self.declared,
            };
            let catalog = Catalog {
                slots: None,
                membership: None,
                opening,
            };
            let plan = super::super::plan::canonical(propose(views(names)), self).unwrap();
            connected(plan, inputs, self, catalog, fences)
        }
    }

    fn view_version(name: &str, incarnation: Incarnation) -> Version {
        Version {
            object: ObjectKey::Module(name.parse().unwrap()),
            facet: Facet::Definition,
            incarnation,
        }
    }

    fn stating(fact: Lifetime) -> Effects {
        Effects {
            lifetimes: vec![fact],
            ..Default::default()
        }
    }

    /// The binding the standing views can hold, and a plan that releases and
    /// installs it.
    fn standing_binding() -> (Binding, Stated) {
        let binding = Binding {
            consumer: view_version("app.reader", Incarnation::Base),
            input: view_version("app.input", Incarnation::Base),
        };
        let dialect = Stated {
            steps: vec![
                ("install", stating(Lifetime::Binds(binding.clone()))),
                ("release", stating(Lifetime::Unbinds(binding.clone()))),
                ("retire", stating(Lifetime::Ends(binding.input.clone()))),
            ],
            ..Default::default()
        };
        (binding, dialect)
    }

    fn read_as(binding: &Binding, stands: bool) -> OpeningBindings {
        let read = BindingRead::Observed(stands.then(|| binding.clone()).into_iter().collect());
        [(binding.consumer.clone(), Ok(read))].into()
    }

    #[test]
    fn the_final_check_reads_opening_evidence_once() {
        let (binding, dialect) = standing_binding();
        let standing = read_as(&binding, true);
        // Given backwards, so the check repairs and then checks again.
        let repaired = dialect
            .finish(&["install", "release"], Some(&standing))
            .unwrap();
        assert_eq!(repaired, views(&["release", "install"]));
        assert_eq!(dialect.reads(), 1);
        // A failed read surfaces, and nothing reads again.
        let error = dialect.finish(&["install", "release"], None).unwrap_err();
        assert!(matches!(error, FinishError::BindingRead { .. }), "{error}");
        assert_eq!(dialect.reads(), 1);
        // A plan with no lifetime facts never asks.
        let silent = Stated::default();
        silent.finish(&["install", "release"], None).unwrap();
        assert_eq!(silent.reads(), 0);
    }

    #[test]
    fn supplied_opening_evidence_reaches_the_final_check() {
        let (binding, dialect) = standing_binding();
        let standing = read_as(&binding, true);
        dialect
            .finish(&["release", "install"], Some(&standing))
            .unwrap();
        let error = dialect.finish(&["release", "install"], None).unwrap_err();
        assert!(
            matches!(
                error,
                FinishError::BindingRead {
                    cause: BindingReadError::NotRead,
                    ..
                }
            ),
            "{error}"
        );
    }

    #[test]
    fn the_final_stage_orders_lifetime_chains_by_the_evidence() {
        let (binding, dialect) = standing_binding();
        // Where the binding stands it is released and then restored. Where it
        // does not, it is installed and then released.
        let restored = dialect.finish(&["install", "release"], Some(&read_as(&binding, true)));
        assert_eq!(restored.unwrap(), views(&["release", "install"]));
        let installed = dialect.finish(&["release", "install"], Some(&read_as(&binding, false)));
        assert_eq!(installed.unwrap(), views(&["install", "release"]));
        // Restored, it holds its input again, and nothing releases it.
        let held = dialect
            .finish(
                &["release", "install", "retire"],
                Some(&read_as(&binding, true)),
            )
            .unwrap_err();
        assert!(matches!(held, FinishError::Lifetime(_)), "{held}");
        assert!(held.to_string().contains("cannot retire"), "{held}");
    }

    struct UnreadMembership;

    impl Dialect for UnreadMembership {
        fn name(&self) -> &'static str {
            "unread membership fixture"
        }
        fn symbolic_effects(
            &self,
            _operation: &pbps_model::operation::Operation,
            _owners: &dyn pbps_model::operation::Owners,
            _before: Snapshot<'_>,
            _after: Snapshot<'_>,
            _facts: &pbps_model::operation::symbolic::Facts,
            _lineage: &pbps_model::operation::Lineage,
        ) -> Result<pbps_model::operation::Effects, OwnerError> {
            use pbps_model::operation::symbolic::{Clause, Fact};
            Ok(pbps_model::operation::Effects {
                symbolic: vec![Clause::Require(Fact::Unread)],
                ..Default::default()
            })
        }

        pbps_dialect::answers_of!(
            MinimalDialect =>
            normalize_type, type_change_risk, fold_ident, quote_ident, lexicon, validate_table,
            intermediate_tables, transaction_framing, probe_framing, implied_grants,
            retype_dependents, enum_rebuild_dependents, recollate_dependents,
            nullability_dependents, foreign_key_types_compatible, holds_descriptions,
            records_conversions, type_change_needs_using, collation_change_risk,
            generated_table_parts, creation_inline, scratch_text_edges_are_guesses,
            generation_column_names, generation_table_name_only, validate_module,
            trigger_table_is_in_text, shares_namespace_with_tables,
            trigger_names_are_database_wide, overloads, relations_have_row_types,
            indexes_share_namespace_with_tables, constraints_share_namespace_with_tables,
            keys_claim_index_name, generated_constraint_names, implicit_relation_names,
            unnamed_primary_key_name, identity_sequence_name, companion_type_names,
            declares_a_constraint, clones_to_partitions, implicit_relation_fallbacks,
            bare_name_rank, rebound_modules, schema_bound_teardown, stale_names,
            ungates_a_restated_trigger, manages_roles, changes_numbering,
            refuses_dropping_last_column, module_edit, alters_modules_in_place,
            rebuilds_tables, needs_table_rebuild, rebuild_performs, rebuild_heads, binds_foreign_keys_to_an_index,
            has_extensions, manages_row_security, puts_checks_back_unvalidated,
            has_cross_database_dependencies, names_relations_in_literals, filter_binds_expression,
            compares_names_exactly, engine_effects, expression_reads, symbolic_facts,
            creates_public_executable_routines, validate_role, validate_partition,
            intermediate_types, preflight, partition_meetings, batch_separator, session_pins,
            reads_back_at_default, declaration_notes, deprecated_types,
            partition_copy_retry, partition_copy_names, unnamed_default_class,
            replaces_proven_modules, retype_stored, rowid_column, resolved_by_name,
        );
    }

    #[test]
    fn a_single_step_with_an_unmet_symbolic_requirement_refuses() {
        use pbps_model::{BoundDatum, PartitionBound, PartitionChange, Schema, TableName, Uid};
        let parent: Uid = "t_aaaaaa".parse().unwrap();
        let child: Uid = "t_bbbbbb".parse().unwrap();
        let parent_name: TableName = "app.p".parse().unwrap();
        let child_name: TableName = "app.a".parse().unwrap();
        let mut schema = Schema::default();
        let mut ids = pbps_model::IdsFile::default();
        for (uid, name) in [(&parent, &parent_name), (&child, &child_name)] {
            ids.tables.insert(uid.clone(), name.clone());
            schema.tables.insert(name.clone(), Default::default());
        }
        let mut plan = propose(ChangeSet {
            changes: vec![PlannedChange::new(Change::Partition(
                PartitionChange::AttachPartition {
                    uid: child.clone(),
                    table: child_name,
                    parent: parent_name,
                    bound: PartitionBound::Range {
                        from: vec![BoundDatum::MinValue],
                        to: vec![BoundDatum::MaxValue],
                    },
                    key: Default::default(),
                    shape: Box::default(),
                    rehearsal: None,
                },
            ))],
        });
        plan.pending_boundaries([crate::order::boundaries::Boundary { parent, child }]);
        let side = Side {
            schema: &schema,
            ids: &ids,
        };
        let error = offline(
            super::super::plan::state(plan),
            Inputs {
                before: side,
                after: side,
                modules: &Default::default(),
            },
            &UnreadMembership,
        )
        .err()
        .expect("a symbolic obligation refuses before the forward edge check");
        assert!(matches!(error, FinishError::Symbolic { .. }));
        let message = error.to_string();
        assert!(
            message.contains("step 0.0 (app.a)") && message.contains("was not read"),
            "{message}"
        );
    }

    #[test]
    fn text_guesses_are_excluded_from_the_forward_check() {
        for source in [Source::Guess, Source::Inferred, Source::Lexical] {
            assert!(!stated(source));
        }
        assert!(stated(Source::Effect));
    }

    #[test]
    fn a_text_guess_does_not_replace_the_incoming_order() {
        let (changes, modules) = backward_views();
        let mut guess = Schedule::new(2);
        guess.prefer(1, 0, OrderReason::Structural);
        assert_eq!(guess.sequence().unwrap(), [1, 0]);
        assert!(guess.constraints().iter().all(|edge| !stated(edge.source)));
        assert_eq!(
            connected_views(changes.clone(), &ModuleDeps::new(), &[])
                .unwrap()
                .changes(),
            &changes
        );
        assert_eq!(
            connected_views(changes, &modules, &[]).unwrap().changes(),
            &views(&["provider", "consumer"])
        );
    }

    #[test]
    fn recording_findings_keeps_every_change_at_its_position() {
        let before = changes();
        let plan = super::super::plan::canonical(propose(before.clone()), &MinimalDialect).unwrap();
        let note = Finding::new("test.note", Severity::Warning, "example note", None);
        let finished = record_findings(
            finish_fixture(plan),
            &[(1, note.clone()), (before.changes.len(), note.clone())],
        );
        let mut expected = before.clone();
        expected.changes[1].findings.push(note);
        assert_eq!(finished.changes(), &expected);
        assert!(finished.proof().validate(&expected).is_ok());
        assert_eq!(
            finished.proof().validate(&before),
            Err(pbps_model::resolver::OrderError::Changed)
        );
    }

    #[test]
    fn remapping_resolver_evidence_keeps_every_change_at_its_position() {
        let before = changes();
        let mut schedule = Schedule::new(before.changes.len());
        schedule.edge(0, 1, Source::Effect, OrderReason::Structural);
        let resolver = super::super::plan::canonical(
            schedule
                .settle(propose(before.clone()))
                .unwrap()
                .into_planning(),
            &MinimalDialect,
        )
        .unwrap();
        let current =
            super::super::plan::canonical(propose(before.clone()), &MinimalDialect).unwrap();
        let remapped = remap_resolver(&resolver, finish_fixture(current), Change::subject).unwrap();
        assert_eq!(remapped.changes(), &before);
        assert_eq!(remapped.proof(), resolver.proof());

        let mut reversed = before;
        reversed.changes.reverse();
        let wrong = super::super::plan::canonical(propose(reversed), &MinimalDialect).unwrap();
        let error = remap_resolver(&resolver, finish_fixture(wrong), Change::subject)
            .err()
            .expect("an existing resolver edge is backward");
        assert!(error.contains("which the resolver orders after it"));
    }
}
