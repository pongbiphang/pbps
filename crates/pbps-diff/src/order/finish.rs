//! The final stage for fresh deployment plans.

use crate::Side;
use pbps_dialect::{Dialect, slots::CatalogFacts};
use pbps_model::operation::{
    BindingReadError, MembershipCatalog, ModuleEdits, OpeningBindings, OperationId, Operations,
    OwnerError, PlanOwners, Snapshot,
};
use pbps_model::plan_names::{PlanNames, PlanNamesError};
use pbps_model::resolver::{OrderReason, OrderingProof};
use pbps_model::{Change, ChangeSet, Finding, ModuleDeps, PlanMode, Text};

pub use super::plan::{Standalone, StandaloneScheduled};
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
        Source::Guess
        | Source::Fallback
        | Source::AnyRemover(_)
        | Source::Inferred
        | Source::Lexical => false,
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
    let Some(schedule) = check(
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
    let mut plan = repair::apply(schedule, plan, fences)?;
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
) -> Result<Option<Schedule>, FinishError> {
    super::plan::reject_pending_rebuild(plan.changes(), false)
        .map_err(FinishError::PendingExpansion)?;
    let owners = PlanOwners::new(
        PlanNames::of(&plan.boundaries.names(plan).changes, inputs.after.ids)
            .map_err(FinishError::NameHistory)?,
        inputs.before.ids,
        inputs.after.ids,
    );
    let modes = if dialect.rebuilds_modules() {
        ModuleEdits::Rebuilt
    } else {
        ModuleEdits::InPlace
    };
    let operations = if plan.boundaries.is_empty() {
        // The physical history is indexed by position. Write/write edges also
        // follow this view when no logical boundary contract owns their order.
        Operations::of_plan(&plan.changes, modes)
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
        .read(dialect, ops, effects, before, &owners)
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
    // The analysis bound the symbolic chains with a draft settlement and no
    // evidence. This check judges the order given (DEC-2993.13).
    let rebinds = super::boundaries::rebinds(effects);
    let bound_by = |effects: &[_], baseline: &Baseline, settled: &[usize]| {
        let mut bound = effects.to_vec();
        super::boundaries::bind_by(
            &operations,
            &mut bound,
            baseline,
            &annotations,
            Some(settled),
        );
        bound
    };
    let given;
    let effects = if rebinds {
        let order: Vec<_> = (0..ops.len()).collect();
        given = bound_by(effects, &baseline, &order);
        &given[..]
    } else {
        effects
    };
    let facts = lifetime::FactIndex::of(effects, &baseline);
    let graph =
        super::edges::graph_indexed(ops, effects, &baseline, inputs.modules, Checks::ALL, &facts);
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
        .filter(|edge| stated(edge.source) && !shadow::catalog_release_waits(ops, edge, stage));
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
    // No pin is a requirement, but a step ahead of every pin of one need has
    // none of the removers before it (DEC-2993.13).
    let pins = graph.edges.iter().filter(|edge| {
        matches!(edge.source, Source::AnyRemover(_))
            && !shadow::catalog_release_waits(ops, edge, stage)
    });
    let unpinned = pins.clone().any(|pin| {
        pins.clone()
            .filter(|other| (other.after, &other.because) == (pin.after, &pin.because))
            .all(|other| other.before >= other.after)
    });
    if let Some(handovers) = handovers
        && (unpinned
            || stated_edges.clone().any(|edge| edge.before >= edge.after)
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
        let mut schedule = Schedule::new(ops.len());
        schedule.final_order(lines);
        // The by-id fallbacks hold here unless they close a circle with what
        // the repair keeps. One the incoming order already runs backward was
        // given up before, and the region check would refuse it as a leg
        // (DEC-2993.13).
        let fallbacks = graph
            .edges
            .iter()
            .filter(|edge| edge.source == Source::Fallback && edge.before < edge.after);
        // The boundaries of a rebinding plan are added below, from the chain
        // of the order everything else settles.
        let boundary =
            |edge: &&Edge| matches!(edge.because, Because::Boundary(_) | Because::Restores(_));
        for edge in stated_edges
            .filter(|edge| !(rebinds && boundary(edge)))
            .chain(fallbacks)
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
                super::schedule::reason(edge, ops),
            );
        }
        for edge in annotations.iter().filter(|edge| stated(edge.source)) {
            schedule.edge(edge.before, edge.after, edge.source, edge.reason);
        }
        // A pin is taken either way round: the repair may have to bring any
        // one of its removers forward. One a region fence forbids is left out,
        // so another remover can answer.
        for pin in pins {
            let pin = Constraint {
                before: pin.before,
                after: pin.after,
                source: pin.source,
                reason: super::schedule::reason(pin, ops),
            };
            if fences.iter().all(|fence| fence.crossed_by(&pin).is_none()) {
                schedule.edge(pin.before, pin.after, pin.source, pin.reason);
            }
        }
        slots::schedule(&mut schedule, &handovers);
        slots::schedule(
            &mut schedule,
            &slots::edges(&slots, catalog.slots, &carried),
        );
        if rebinds {
            let mut draft = schedule.clone();
            repair::legs(&mut draft, fences);
            // Where even this is refused, the boundaries of the order given
            // stand: more constraints cannot make a schedule settle.
            let again = draft
                .sequence()
                .ok()
                .map(|order| bound_by(effects, &baseline, &order));
            let rebound = again.map(|again| {
                super::edges::graph_indexed(
                    ops,
                    &again,
                    &baseline,
                    inputs.modules,
                    Checks::ALL,
                    &facts,
                )
            });
            let rebound = rebound.as_ref().unwrap_or(&graph);
            if let Some(problem) = rebound.symbolic_unmet.first() {
                let obligation = super::schedule::symbolic_obligation(problem, ops);
                return Err(FinishError::Symbolic {
                    step: label(obligation.operation),
                    reason: obligation.refusal,
                });
            }
            for edge in rebound.edges.iter().filter(|edge| {
                boundary(edge)
                    && stated(edge.source)
                    && !shadow::catalog_release_waits(ops, edge, stage)
            }) {
                schedule.edge(
                    edge.before,
                    edge.after,
                    edge.source,
                    super::schedule::reason(edge, ops),
                );
            }
        }
        return Ok(Some(schedule));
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
pub(crate) mod tests {
    use super::*;
    use crate::order::{Schedule, Source, propose};
    use pbps_dialect::MinimalDialect;
    use pbps_model::finding::Severity;
    use pbps_model::operation::{
        Binding, BindingRead, Effects, Facet, Incarnation, Lifetime, ObjectKey, Requirement,
        Resource, Version,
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
        let operations = Operations::of_plan(&changes().changes, ModuleEdits::InPlace);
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

    fn views(names: &[&str]) -> ChangeSet {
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

    /// The methods a dialect fixture has to have, answered as `MinimalDialect`
    /// does.
    macro_rules! as_minimal {
        () => {
            fn lexicon(&self) -> pbps_dialect::Lexicon {
                MinimalDialect.lexicon()
            }
            fn quote_ident(&self, ident: &str) -> Result<String, pbps_dialect::DialectError> {
                MinimalDialect.quote_ident(ident)
            }
            fn normalize_type(
                &self,
                ty: &pbps_model::ColumnType,
            ) -> Result<pbps_model::ColumnType, pbps_dialect::DialectError> {
                MinimalDialect.normalize_type(ty)
            }
            fn type_change_risk(
                &self,
                from: &pbps_model::ColumnType,
                to: &pbps_model::ColumnType,
            ) -> pbps_dialect::TypeChangeRisk {
                MinimalDialect.type_change_risk(from, to)
            }
            fn validate_table(
                &self,
                name: &pbps_model::TableName,
                table: &pbps_model::Table,
            ) -> Vec<pbps_dialect::DialectError> {
                MinimalDialect.validate_table(name, table)
            }
            fn transaction_framing(
                &self,
                zone: &pbps_model::SessionZone,
            ) -> pbps_dialect::TransactionFraming {
                MinimalDialect.transaction_framing(zone)
            }
            fn probe_framing(&self) -> Option<pbps_dialect::TransactionFraming> {
                MinimalDialect.probe_framing()
            }
            fn fold_ident<'a>(&self, ident: &'a str) -> std::borrow::Cow<'a, str> {
                MinimalDialect.fold_ident(ident)
            }
            fn intermediate_tables(
                &self,
                change: &Change,
                strategy: pbps_model::Strategy,
            ) -> Result<Vec<pbps_model::TableName>, pbps_dialect::DialectError> {
                MinimalDialect.intermediate_tables(change, strategy)
            }
        };
    }

    struct ExpressionFacts {
        emits: bool,
    }

    impl Dialect for ExpressionFacts {
        fn name(&self) -> &'static str {
            "expression facts fixture"
        }
        as_minimal!();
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
            _owners: &dyn pbps_model::operation::Owners,
            evidence: Option<&pbps_model::operation::OpeningBindings>,
        ) -> Result<pbps_model::operation::OpeningBindings, BindingReadError> {
            assert!(self.emits, "opening bindings require a lifetime fact");
            Ok(evidence.cloned().unwrap_or_default())
        }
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
    pub(crate) struct Stated {
        pub(crate) steps: Vec<(&'static str, Effects)>,
        pub(crate) reads: AtomicUsize,
    }

    impl Dialect for Stated {
        fn name(&self) -> &'static str {
            "stated lifetimes fixture"
        }
        as_minimal!();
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
            owners: &dyn pbps_model::operation::Owners,
            evidence: Option<&OpeningBindings>,
        ) -> Result<OpeningBindings, BindingReadError> {
            self.reads.fetch_add(1, Ordering::Relaxed);
            MinimalDialect.opening_bindings(operations, before, owners, evidence)
        }
    }

    impl Stated {
        fn reads(&self) -> usize {
            self.reads.swap(0, Ordering::Relaxed)
        }

        /// Finishes the plan that creates `views`, over a baseline holding the
        /// standing views `app.reader` and `app.input`.
        fn finish(
            &self,
            names: &[&str],
            opening: Option<&OpeningBindings>,
        ) -> Result<ChangeSet, FinishError> {
            self.finish_behind(names, opening, &[])
        }

        fn finish_behind(
            &self,
            names: &[&str],
            opening: Option<&OpeningBindings>,
            fences: &[Fence],
        ) -> Result<ChangeSet, FinishError> {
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
                modules: &Default::default(),
            };
            let catalog = Catalog {
                slots: None,
                membership: None,
                opening,
            };
            let plan = super::super::plan::canonical(propose(views(names)), self).unwrap();
            connected(plan, inputs, self, catalog, fences).map(|done| done.changes().clone())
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

        // Three writers of one new version: the one with no lifetime fact
        // cannot hold the other two to their ids.
        let version = view_version("app.provider", Incarnation::Final);
        let writes = |facts: Vec<Lifetime>| Effects {
            lifetimes: facts,
            rewrites: vec![Resource::Object(
                version.object.clone(),
                version.incarnation,
            )],
            ..Default::default()
        };
        let writers = Stated {
            steps: vec![
                ("end", writes(vec![Lifetime::Ends(version.clone())])),
                ("plain", writes(vec![])),
                ("start", writes(vec![Lifetime::Starts(version.clone())])),
            ],
            ..Default::default()
        };
        let done = writers.finish(&["end", "plain", "start"], Some(&Default::default()));
        assert_eq!(done.unwrap(), views(&["plain", "start", "end"]));
    }

    fn recorded_table() -> pbps_model::operation::Recorded {
        let mut ids = pbps_model::IdsFile::default();
        let name: pbps_model::TableName = "app.one".parse().unwrap();
        ids.tables.insert("t_aaaaaa".parse().unwrap(), name.clone());
        let schema = pbps_model::Schema {
            tables: [(name.clone(), Default::default())].into(),
            ..Default::default()
        };
        let snapshot = Snapshot {
            schema: &schema,
            ids: &ids,
        };
        let owners = PlanOwners::new(PlanNames::of(&[], &ids).unwrap(), &ids, &ids);
        let table = pbps_model::operation::base_table_named(&owners, snapshot, &name)
            .unwrap()
            .unwrap();
        let ObjectKey::Table(table) = table.table_key() else {
            unreachable!()
        };
        table
    }

    #[test]
    fn column_order_never_yields_to_a_lifetime_leg() {
        // Both steps write `key`, and a lifetime leg asks for them backwards.
        let finish = |key: ObjectKey| {
            let version = Version {
                object: key.clone(),
                facet: Facet::Shape,
                incarnation: Incarnation::Final,
            };
            let writes = |fact| Effects {
                rewrites: vec![Resource::Object(key.clone(), Incarnation::Final)],
                ..stating(fact)
            };
            let dialect = Stated {
                steps: vec![
                    ("first", writes(Lifetime::Needs(version.clone()))),
                    ("second", writes(Lifetime::Starts(version.clone()))),
                ],
                ..Default::default()
            };
            dialect.finish(&["first", "second"], Some(&Default::default()))
        };
        // Reversed, the table's columns would stand in another order.
        let error = finish(ObjectKey::ColumnOrder(recorded_table())).unwrap_err();
        assert!(matches!(error, FinishError::Cycle(_)), "{error}");
        let yielded = finish(ObjectKey::Table(recorded_table())).unwrap();
        assert_eq!(yielded, views(&["second", "first"]));
    }

    #[test]
    fn a_writer_edge_yields_against_the_final_constraints() {
        let version = view_version("app.provider", Incarnation::Final);
        let writes = |facts: Vec<Lifetime>| Effects {
            lifetimes: facts,
            rewrites: vec![Resource::Object(
                version.object.clone(),
                version.incarnation,
            )],
            ..Default::default()
        };
        let fences = [Fence::Leg {
            name: "the resolver's retained order",
            before: 2,
            after: 0,
            reason: OrderReason::Binding,
        }];
        let a = writes(vec![]);
        let b = writes(vec![Lifetime::Starts(version.clone())]);
        let finish = |c: Effects| {
            let dialect = Stated {
                steps: vec![("a", a.clone()), ("b", b.clone()), ("c", c)],
                ..Default::default()
            };
            dialect.finish_behind(&["a", "b", "c"], Some(&Default::default()), &fences)
        };
        // The by-id edge `a -> b`, the leg `b -> c` and the fence `c -> a`
        // are a circle only the repair holds whole.
        let reads = stating(Lifetime::Needs(version.clone()));
        assert_eq!(finish(reads.clone()).unwrap(), views(&["b", "c", "a"]));
        // Without that leg there is no circle, and the ids still order the two.
        assert_eq!(finish(Effects::default()).unwrap(), views(&["c", "a", "b"]));

        // The repaired order, with the ids the steps came with: what gave way
        // is no finding, while the same edge with no lifetime fact is one.
        let operations =
            Operations::of_plan(&views(&["a", "b", "c"]).changes, ModuleEdits::InPlace);
        let reordered = crate::order::reordered_operations(&operations, &[1, 2, 0]);
        let verify = |effects: [Effects; 3]| {
            crate::order::verify::verify(
                reordered.as_slice(),
                &effects,
                &crate::order::Baseline::empty(),
                &Default::default(),
            )
        };
        assert_eq!(verify([b.clone(), reads, a.clone()]), []);
        let silent = writes(vec![]);
        assert!(!verify([silent.clone(), Effects::default(), silent]).is_empty());
    }

    #[test]
    fn a_baseline_reader_precedes_every_remover_whose_order_can_yield() {
        let key = ObjectKey::Module("app.input".parse().unwrap());
        let version = view_version("app.input", Incarnation::Final);
        let removes = |facts: Vec<Lifetime>| Effects {
            lifetimes: facts,
            removes: vec![Resource::Object(key.clone(), Incarnation::Base)],
            ..Default::default()
        };
        let reader = Effects {
            requires: vec![Requirement::Is(key.clone(), Incarnation::Base)],
            ..Default::default()
        };
        // The removers the reader is ordered before, by position.
        let before = |facts: [Vec<Lifetime>; 2]| {
            let [a, b] = facts.map(&removes);
            let operations =
                Operations::of_plan(&views(&["a", "b", "r"]).changes, ModuleEdits::InPlace);
            crate::order::graph(
                operations.as_slice(),
                &[a, b, reader.clone()],
                &crate::order::Baseline::from_keys([key.clone()]),
                &Default::default(),
                crate::order::Checks::ALL,
            )
            .edges
            .iter()
            .filter(|edge| edge.before == 2)
            .map(|edge| edge.after)
            .collect::<Vec<_>>()
        };
        let facts = [
            vec![Lifetime::Needs(version.clone())],
            vec![Lifetime::Starts(version.clone())],
        ];
        assert_eq!(before(facts.clone()), [0, 1]);
        // With no lifetime fact the lowest id still runs first.
        assert_eq!(before([vec![], vec![]]), [0]);

        // The leg puts the second remover first, so the reader must not wait
        // for the first one alone.
        let [a, b] = facts.map(&removes);
        let dialect = Stated {
            steps: vec![("a", a), ("b", b), ("r", reader.clone())],
            ..Default::default()
        };
        let done = dialect.finish(&["a", "b", "r"], Some(&Default::default()));
        assert_eq!(done.unwrap(), views(&["r", "b", "a"]));
    }

    /// `a` and `b` each end `app.input` as it stands, and `c` needs it gone.
    /// `leg` asks for `c` before `a`. A `ReleaseGap` also takes `d`, which
    /// makes it again.
    fn two_removers(needs: &Requirement, leg: bool) -> Vec<(&'static str, Effects)> {
        let key = needs.key().clone();
        let provider = view_version("app.provider", Incarnation::Final);
        let removes = Effects {
            removes: vec![Resource::Object(key.clone(), Incarnation::Base)],
            ..Default::default()
        };
        let mut a = removes.clone();
        // Naming the object is what lets its writers' ids give way.
        let mut c = stating(Lifetime::Starts(Version {
            facet: Facet::Shape,
            ..view_version("app.input", Incarnation::Final)
        }));
        c.requires.push(needs.clone());
        if leg {
            a.lifetimes.push(Lifetime::Needs(provider.clone()));
            c.lifetimes.push(Lifetime::Starts(provider));
        }
        let mut steps = vec![("a", a), ("b", removes), ("c", c)];
        if matches!(needs, Requirement::ReleaseGap(_)) {
            let again = Effects {
                creates: vec![Resource::Object(key, Incarnation::Final)],
                ..Default::default()
            };
            steps.push(("d", again));
        }
        steps
    }

    #[test]
    fn an_absence_requirement_does_not_pin_the_lowest_id_remover() {
        let key = ObjectKey::Module("app.input".parse().unwrap());
        let region = [Fence::Region {
            name: "a region",
            positions: vec![2],
        }];
        for needs in [
            Requirement::Absent(key.clone()),
            Requirement::NotBoundTo {
                surface: key.clone(),
                target: recorded_table(),
            },
            Requirement::ReleaseGap(key.clone()),
        ] {
            let again = matches!(needs, Requirement::ReleaseGap(_));
            let names = |first: [&'static str; 3]| {
                let mut names = first.to_vec();
                names.extend(again.then_some("d"));
                names
            };
            let steps = |leg: bool, facts: bool| {
                let mut steps = two_removers(&needs, leg);
                if !facts {
                    steps.iter_mut().for_each(|step| step.1.lifetimes.clear());
                }
                steps
            };
            let finish = |leg, facts, given, fences: &[Fence]| {
                let dialect = Stated {
                    steps: steps(leg, facts),
                    ..Default::default()
                };
                let done = dialect.finish_behind(&names(given), Some(&Default::default()), fences);
                done.unwrap_or_else(|error| panic!("{needs:?} {leg} {given:?}: {error}"))
            };
            let ordered = |expected| views(&names(expected));
            // The leg puts the step before the lowest id, so the other
            // remover answers.
            let done = finish(true, true, ["a", "b", "c"], &[]);
            assert_eq!(done, ordered(["b", "c", "a"]), "{needs:?}");
            let done = finish(false, true, ["a", "b", "c"], &[]);
            assert_eq!(done, ordered(["a", "b", "c"]), "{needs:?}");
            // Ahead of every remover, the step is moved behind them.
            let done = finish(false, true, ["c", "a", "b"], &[]);
            assert_eq!(done, ordered(["a", "b", "c"]), "{needs:?}");
            // A region keeps `b` where it is, so `a` alone is brought forward.
            let done = finish(false, true, ["c", "a", "b"], &region);
            assert_eq!(done, ordered(["a", "c", "b"]), "{needs:?}");
            // With no lifetime fact the lowest id is the remover waited for.
            let done = finish(false, false, ["c", "a", "b"], &[]);
            assert_eq!(done, ordered(["a", "c", "b"]), "{needs:?}");

            // The edges into the step from its removers, and what is sealed
            // when the three run in the order given.
            let sealed = |facts: bool| {
                let steps = steps(false, facts);
                let effects: Vec<Effects> = steps.into_iter().map(|step| step.1).collect();
                let changes = views(&names(["a", "b", "c"]));
                let operations = Operations::of_plan(&changes.changes, ModuleEdits::InPlace);
                let graph = crate::order::graph(
                    operations.as_slice(),
                    &effects,
                    &crate::order::Baseline::from_keys([key.clone()]),
                    &Default::default(),
                    crate::order::Checks::ALL,
                );
                let pins: Vec<_> = graph
                    .edges
                    .iter()
                    .filter(|e| e.after == 2 && matches!(e.because, Because::Frees(_)))
                    .map(|e| (e.before, e.source))
                    .collect();
                let schedule = Schedule::of_graph(&graph, operations.as_slice());
                let settled = schedule.settle_raw(changes).unwrap();
                let proof = settled.proof.edges();
                let sealed = proof
                    .iter()
                    .filter(|e| e.after == 2 && e.before < 2)
                    .count();
                (pins, sealed)
            };
            let soft = vec![(0, Source::AnyRemover(0)), (1, Source::AnyRemover(0))];
            assert_eq!(sealed(true), (soft, 0), "{needs:?}");
            assert_eq!(sealed(false), (vec![(0, Source::Effect)], 1), "{needs:?}");
        }
    }

    /// `c` needs `app.input` gone and precedes `a`; `a` and `b` end it. `b`
    /// needs `app.reader` gone; `a` and `x` end that. Only `x, b, c, a` runs.
    #[test]
    fn every_need_keeps_one_of_its_removers() {
        let input = ObjectKey::Module("app.input".parse().unwrap());
        let reader = ObjectKey::Module("app.reader".parse().unwrap());
        let gate = ObjectKey::Module("app.gate".parse().unwrap());
        let ends = |keys: &[&ObjectKey]| Effects {
            removes: keys
                .iter()
                .map(|&key| Resource::Object(key.clone(), Incarnation::Base))
                .collect(),
            ..Default::default()
        };
        // Naming an object is what lets its writers' ids give way.
        let names = |name: &str| {
            Lifetime::Starts(Version {
                facet: Facet::Shape,
                ..view_version(name, Incarnation::Final)
            })
        };
        let given = ["c", "b", "a", "x"];
        let steps = |facts: bool| {
            let mut c = Effects {
                requires: vec![Requirement::Absent(input.clone())],
                creates: vec![Resource::Object(gate.clone(), Incarnation::Final)],
                ..Default::default()
            };
            let mut b = ends(&[&input]);
            b.requires.push(Requirement::Absent(reader.clone()));
            let mut a = ends(&[&input, &reader]);
            a.requires.push(Requirement::Exists(gate.clone()));
            if facts {
                c.lifetimes.push(names("app.input"));
                b.lifetimes.push(names("app.reader"));
            }
            vec![("c", c), ("b", b), ("a", a), ("x", ends(&[&reader]))]
        };
        let settled = |facts: bool| {
            let effects: Vec<Effects> = steps(facts).into_iter().map(|step| step.1).collect();
            let changes = views(&given);
            let operations = Operations::of_plan(&changes.changes, ModuleEdits::InPlace);
            let graph = crate::order::graph(
                operations.as_slice(),
                &effects,
                &crate::order::Baseline::from_keys([input.clone(), reader.clone()]),
                &Default::default(),
                crate::order::Checks::ALL,
            );
            let schedule = Schedule::of_graph(&graph, operations.as_slice());
            schedule.settle_raw(changes).map(|settled| settled.changes)
        };
        let finished = |facts: bool| {
            let dialect = Stated {
                steps: steps(facts),
                ..Default::default()
            };
            dialect.finish(&given, Some(&Default::default()))
        };
        let valid = views(&["x", "b", "c", "a"]);
        assert_eq!(settled(true).unwrap(), valid);
        assert_eq!(finished(true).unwrap(), valid);
        // With no lifetime fact the lowest ids are requirements: a circle.
        let refused = settled(false).unwrap_err();
        assert!(
            matches!(refused, crate::order::Refusal::Cycle { .. }),
            "{refused:?}"
        );
        let refused = finished(false).unwrap_err();
        assert!(matches!(refused, FinishError::Cycle(_)), "{refused}");
    }

    #[test]
    fn the_repair_names_a_need_no_order_meets() {
        let key = ObjectKey::Module("app.input".parse().unwrap());
        let gate = ObjectKey::Module("app.gate".parse().unwrap());
        // Both removers of `app.input` follow the step that needs it gone.
        let refusal = |facts: bool| {
            let removes = Effects {
                removes: vec![Resource::Object(key.clone(), Incarnation::Base)],
                requires: vec![Requirement::Exists(gate.clone())],
                ..Default::default()
            };
            let mut c = Effects {
                requires: vec![Requirement::Absent(key.clone())],
                creates: vec![Resource::Object(gate.clone(), Incarnation::Final)],
                ..Default::default()
            };
            if facts {
                c.lifetimes.push(Lifetime::Starts(Version {
                    facet: Facet::Shape,
                    ..view_version("app.input", Incarnation::Final)
                }));
            }
            let dialect = Stated {
                steps: vec![("a", removes.clone()), ("b", removes), ("c", c)],
                ..Default::default()
            };
            let error = dialect.finish(&["c", "a", "b"], Some(&Default::default()));
            let error = error.unwrap_err();
            assert!(matches!(error, FinishError::Cycle(_)), "{error}");
            error.to_string()
        };
        let told = refusal(true);
        for name in ["app.a", "app.b"] {
            assert!(told.contains(name), "{told}");
        }
        assert!(
            told.contains("(or another remover) must run before"),
            "{told}"
        );
        // With no lifetime fact the lowest id is simply required.
        let told = refusal(false);
        assert!(!told.contains("another remover"), "{told}");
    }

    #[test]
    fn a_stage_closure_does_not_follow_a_fallback() {
        // `r` has to precede `w`, which rewrites `app.input`. `x` only shares
        // the order of two writes with `w`.
        let released = ObjectKey::Module("app.input".parse().unwrap());
        let shared = view_version("app.provider", Incarnation::Final);
        let writes = Resource::Object(shared.object.clone(), shared.incarnation);
        let order = |facts: Vec<Lifetime>| {
            let w = Effects {
                lifetimes: facts,
                rewrites: vec![
                    Resource::Object(released.clone(), Incarnation::Final),
                    writes.clone(),
                ],
                ..Default::default()
            };
            let x = Effects {
                rewrites: vec![writes.clone()],
                ..Default::default()
            };
            let r = Effects {
                requires: vec![Requirement::BeforeRewrite(released.clone())],
                ..Default::default()
            };
            let dialect = Stated {
                steps: vec![("w", w), ("x", x), ("r", r)],
                ..Default::default()
            };
            let schema = pbps_model::Schema::default();
            let side = Side {
                schema: &schema,
                ids: &Default::default(),
            };
            let plan = propose(views(&["w", "x", "r"]));
            crate::order::before_rewrites(plan, side, side, &dialect, &Default::default(), None)
                .unwrap()
                .changes()
                .clone()
        };
        let stated = vec![Lifetime::Starts(shared.clone())];
        assert_eq!(order(stated), views(&["x", "r", "w"]));
        // With no lifetime fact `x` waits for `w`, and moves with it.
        assert_eq!(order(vec![]), views(&["r", "w", "x"]));
    }

    /// Reads membership facts for the attach beside the writers it states.
    struct Meeting {
        writers: Stated,
        facts: pbps_model::operation::symbolic::Facts,
        child: pbps_model::operation::Recorded,
        standing: OpeningBindings,
    }

    impl Dialect for Meeting {
        fn name(&self) -> &'static str {
            "stated lifetimes beside a membership meeting"
        }
        as_minimal!();
        fn engine_effects(
            &self,
            op: &pbps_model::operation::Operation,
            owners: &dyn pbps_model::operation::Owners,
            before: Snapshot<'_>,
            after: Snapshot<'_>,
            catalog: Option<&CatalogFacts>,
            captured: &pbps_model::operation::Captured,
        ) -> Result<Effects, OwnerError> {
            self.writers
                .engine_effects(op, owners, before, after, catalog, captured)
        }
        fn symbolic_facts(
            &self,
            _before: Snapshot<'_>,
            _after: Snapshot<'_>,
            _stored: &MembershipCatalog,
        ) -> pbps_model::operation::symbolic::Facts {
            self.facts.clone()
        }
        fn symbolic_effects(
            &self,
            op: &pbps_model::operation::Operation,
            _owners: &dyn pbps_model::operation::Owners,
            _before: Snapshot<'_>,
            _after: Snapshot<'_>,
            _facts: &pbps_model::operation::symbolic::Facts,
            _lineage: &pbps_model::operation::Lineage,
        ) -> Result<Effects, OwnerError> {
            use pbps_model::operation::symbolic::{Boundary, Clause, Move, MoveKind};
            if !matches!(op.change(), Change::Partition(_)) {
                return Ok(Default::default());
            }
            Ok(Effects {
                symbolic: vec![Clause::Move(Move {
                    parent: self.facts.parents.first().unwrap().clone(),
                    child: self.child.clone(),
                    kind: MoveKind::Attach,
                    consumes: None,
                    boundary: Boundary::All(vec![]),
                })],
                ..Default::default()
            })
        }
        fn opening_bindings(
            &self,
            _operations: &[pbps_model::operation::Operation],
            _before: Snapshot<'_>,
            _owners: &dyn pbps_model::operation::Owners,
            _evidence: Option<&OpeningBindings>,
        ) -> Result<OpeningBindings, BindingReadError> {
            Ok(self.standing.clone())
        }
    }

    /// `install`, the lower id, binds a standing pair that `release` unbinds,
    /// and both write one object and one symbolic value of `app.p`. The opening
    /// read says the pair stands, so it is released first, and the chain of
    /// that value has to run the same way.
    #[test]
    fn the_final_chain_follows_the_opening_evidence() {
        use pbps_model::operation::symbolic::{
            Cell, Clause, Datum, Fact, Facts, Key, Lifetime as Physical, Ownership, PhysicalOrigin,
            Property, RecursiveWrite, Scope, State, Value, Version as Held, WritePolicy,
        };
        use pbps_model::{
            ColumnChange, ColumnRef, PartitionBound, PartitionChange, PartitionOf, Schema,
            TableName, Uid,
        };
        let parent_uid: Uid = "t_aaaaaa".parse().unwrap();
        let child_uid: Uid = "t_bbbbbb".parse().unwrap();
        let column_uid: Uid = "c_aaaaaa".parse().unwrap();
        let parent_name: TableName = "app.p".parse().unwrap();
        let child_name: TableName = "app.a".parse().unwrap();
        let bound = PartitionBound::Range {
            from: vec![pbps_model::BoundDatum::MinValue],
            to: vec![pbps_model::BoundDatum::MaxValue],
        };
        let table = pbps_model::Table {
            columns: [(
                "c".into(),
                pbps_model::Column::new("integer".parse().unwrap()),
            )]
            .into_iter()
            .collect(),
            ..Default::default()
        };
        let mut ids = pbps_model::IdsFile::default();
        let mut schema = Schema::default();
        for (uid, name) in [(&parent_uid, &parent_name), (&child_uid, &child_name)] {
            ids.tables.insert(uid.clone(), name.clone());
            schema.tables.insert(name.clone(), table.clone());
        }
        ids.columns
            .insert(column_uid.clone(), ColumnRef::new(parent_name.clone(), "c"));
        ids.columns.insert(
            "c_bbbbbb".parse().unwrap(),
            ColumnRef::new(child_name.clone(), "c"),
        );
        for name in ["app.reader", "app.input"] {
            let Change::Module(pbps_model::ModuleChange::CreateModule { module, .. }) =
                views(&["standing"]).changes.remove(0).change
            else {
                unreachable!()
            };
            schema.modules.insert(name.parse().unwrap(), *module);
        }
        let mut attached = schema.clone();
        let child_table = attached.tables.get_mut(&child_name).unwrap();
        child_table.columns = Default::default();
        child_table.partition_of = Some(PartitionOf {
            parent: parent_name.clone(),
            bound: bound.clone(),
            columns: Default::default(),
        });
        // A partition holds no column identity of its own.
        let mut attached_ids = ids.clone();
        attached_ids
            .columns
            .retain(|_, column| column.table != child_name);

        let recorded = |name: &TableName| {
            let snapshot = Snapshot {
                schema: &schema,
                ids: &ids,
            };
            let owners = PlanOwners::new(PlanNames::of(&[], &ids).unwrap(), &ids, &ids);
            let found = pbps_model::operation::base_table_named(&owners, snapshot, name)
                .unwrap()
                .unwrap();
            let ObjectKey::Table(table) = found.table_key() else {
                unreachable!()
            };
            table
        };
        let (parent, child) = (recorded(&parent_name), recorded(&child_name));
        let value = |text: &str| {
            Fact::Known(Value {
                datum: Datum::Definition(text.into()),
                bindings: Default::default(),
                ownership: Ownership::Own,
            })
        };
        let opening = Cell {
            value: value("base"),
            version: Held::Base,
            origin: Some(PhysicalOrigin {
                table: parent.clone(),
                object: ObjectKey::Table(parent.clone()),
                birth: Held::Base,
            }),
        };
        let facts = Facts {
            parents: [parent.clone()].into(),
            base: State {
                tables: [parent.clone(), child.clone()].into(),
                cells: [((parent.clone(), Property::Address), opening)].into(),
                members: Default::default(),
            },
            goal: Default::default(),
        };

        let (binding, _) = standing_binding();
        let write = |to: &str, fact: Option<Lifetime>| Effects {
            lifetimes: fact.into_iter().collect(),
            rewrites: vec![Resource::Object(
                binding.input.object.clone(),
                binding.input.incarnation,
            )],
            symbolic: vec![Clause::Recurse(RecursiveWrite {
                key: Key {
                    parent: parent.clone(),
                    property: Property::Address,
                },
                input: Held::Base,
                from: value("base"),
                to: value(to),
                scope: Scope::ParentOnly,
                policy: WritePolicy::PreserveOwnership,
                lifetime: Physical::Retain,
            })],
            ..Default::default()
        };

        let mut given = views(&["install", "release"]).changes;
        given.push(PlannedChange::new(Change::Column(
            ColumnChange::AlterColumnDefault {
                uid: column_uid,
                column: ColumnRef::new(parent_name.clone(), "c"),
                from: None,
                to: Some("1".into()),
            },
        )));
        given.push(PlannedChange::new(Change::Partition(
            PartitionChange::AttachPartition {
                uid: child_uid.clone(),
                table: child_name.clone(),
                parent: parent_name.clone(),
                bound,
                key: Default::default(),
                shape: Box::default(),
                rehearsal: None,
            },
        )));

        let finished = |lifetimes: bool| {
            let dialect = Meeting {
                writers: Stated {
                    steps: vec![
                        (
                            "install",
                            write(
                                "install",
                                lifetimes.then(|| Lifetime::Binds(binding.clone())),
                            ),
                        ),
                        (
                            "release",
                            write(
                                "release",
                                lifetimes.then(|| Lifetime::Unbinds(binding.clone())),
                            ),
                        ),
                    ],
                    ..Default::default()
                },
                facts: facts.clone(),
                child: child.clone(),
                standing: read_as(&binding, true),
            };
            let mut plan = propose(ChangeSet {
                changes: given.clone(),
            });
            plan.pending_boundaries(
                [crate::order::boundaries::Boundary {
                    parent: parent_uid.clone(),
                    child: child_uid.clone(),
                }],
                ModuleEdits::InPlace,
            );
            let inputs = Inputs {
                before: Side {
                    schema: &schema,
                    ids: &ids,
                },
                after: Side {
                    schema: &attached,
                    ids: &attached_ids,
                },
                modules: &Default::default(),
            };
            let done = offline(super::super::plan::state(plan), inputs, &dialect)
                .unwrap_or_else(|error| panic!("{lifetimes}: {error}"));
            let steps = done.changes().changes.iter();
            steps.map(|step| step.change.clone()).collect::<Vec<_>>()
        };
        let ordered = |positions: [usize; 4]| positions.map(|at| given[at].change.clone());
        assert_eq!(finished(true), ordered([1, 0, 2, 3]));
        // With no lifetime fact the ids chain the writers.
        assert_eq!(finished(false), ordered([0, 1, 2, 3]));
    }

    struct UnreadMembership;

    impl Dialect for UnreadMembership {
        fn name(&self) -> &'static str {
            "unread membership fixture"
        }
        fn lexicon(&self) -> pbps_dialect::Lexicon {
            MinimalDialect.lexicon()
        }
        fn quote_ident(&self, ident: &str) -> Result<String, pbps_dialect::DialectError> {
            MinimalDialect.quote_ident(ident)
        }
        fn normalize_type(
            &self,
            ty: &pbps_model::ColumnType,
        ) -> Result<pbps_model::ColumnType, pbps_dialect::DialectError> {
            MinimalDialect.normalize_type(ty)
        }
        fn type_change_risk(
            &self,
            from: &pbps_model::ColumnType,
            to: &pbps_model::ColumnType,
        ) -> pbps_dialect::TypeChangeRisk {
            MinimalDialect.type_change_risk(from, to)
        }
        fn validate_table(
            &self,
            name: &pbps_model::TableName,
            table: &pbps_model::Table,
        ) -> Vec<pbps_dialect::DialectError> {
            MinimalDialect.validate_table(name, table)
        }
        fn transaction_framing(
            &self,
            zone: &pbps_model::SessionZone,
        ) -> pbps_dialect::TransactionFraming {
            MinimalDialect.transaction_framing(zone)
        }
        fn probe_framing(&self) -> Option<pbps_dialect::TransactionFraming> {
            MinimalDialect.probe_framing()
        }
        fn fold_ident<'a>(&self, ident: &'a str) -> std::borrow::Cow<'a, str> {
            MinimalDialect.fold_ident(ident)
        }
        fn intermediate_tables(
            &self,
            change: &Change,
            strategy: pbps_model::Strategy,
        ) -> Result<Vec<pbps_model::TableName>, pbps_dialect::DialectError> {
            MinimalDialect.intermediate_tables(change, strategy)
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
        plan.pending_boundaries(
            [crate::order::boundaries::Boundary { parent, child }],
            ModuleEdits::InPlace,
        );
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
