use super::{Constraint, Fence, FinishError, OrderReason, PlanningPlan, Schedule, Source, label};
use crate::order::schedule::Settled;
use crate::order::{Edge, Refusal};
use std::collections::BTreeSet;

impl Fence {
    pub(super) fn backward(&self) -> bool {
        matches!(self, Self::Leg { before, after, .. } if before >= after)
    }

    pub(super) fn validate(&self, steps: usize) -> Result<(), FinishError> {
        let name = match self {
            Self::Region { name, positions }
                if positions.last().is_some_and(|&at| at >= steps)
                    || positions.windows(2).any(|p| p[0] >= p[1]) =>
            {
                name
            }
            Self::Leg {
                name,
                before,
                after,
                ..
            } if *before >= steps || *after >= steps => name,
            Self::Region { .. } | Self::Leg { .. } => return Ok(()),
        };
        Err(FinishError::FenceEvidence {
            fence: name,
            detail: format!("invalid positions for a plan of {steps} steps"),
        })
    }

    fn crossed_by(&self, edge: &Constraint) -> Option<&'static str> {
        let Self::Region { name, positions } = self else {
            return None;
        };
        // Sink takes the first ready position. If each leg between gaps is
        // forward, the earliest unfinished gap always has a ready step in a
        // DAG. A backward leg spanning an anchor makes that order impossible.
        let anchor = positions.partition_point(|&at| at < edge.after);
        positions
            .get(anchor)
            .is_some_and(|&at| at <= edge.before)
            .then_some(*name)
    }
}

/// Chains the steps no backward constraint reaches, so the proof keeps their
/// incoming order. `refused` holds the constraints of the order first refused:
/// a relaxed candidate lacks some, and by its own alone the chain could seal a
/// pair it gave up (DEC-3250.1).
pub(super) fn retain_other_steps(
    schedule: &mut Schedule,
    steps: usize,
    refused: &BTreeSet<Constraint>,
) {
    let mut outgoing = vec![Vec::new(); steps];
    let mut pending = Vec::new();
    // A union, not a chain: on the first repair `refused` is the schedule's
    // own set, and each constraint is walked once.
    for edge in schedule.constraints().union(refused) {
        outgoing[edge.before].push(edge.after);
        if edge.before >= edge.after {
            pending.extend([edge.before, edge.after]);
        }
    }
    let mut moving = vec![false; steps];
    while let Some(at) = pending.pop() {
        if !std::mem::replace(&mut moving[at], true) {
            pending.extend(outgoing[at].iter().copied());
        }
    }
    let retained = (0..steps).filter(|&at| !moving[at]);
    for (before, after) in retained.clone().zip(retained.skip(1)) {
        schedule.edge(before, after, Source::Execution, OrderReason::Structural);
    }
}

/// Why no repaired order settled.
pub(super) struct Refused {
    pub(super) error: FinishError,
    /// The edges of the circle the settlement stopped at, where it was one. A
    /// fence can name the refusal while a circle is behind it.
    pub(super) circle: Option<Vec<Constraint>>,
}

fn circle(error: &Refusal) -> Option<Vec<Constraint>> {
    if let Refusal::Cycle { edges, .. } = error {
        Some(edges.clone())
    } else {
        None
    }
}

/// `refused` is the order first refused: `base` itself, or what a relaxed
/// `base` was made from.
pub(super) fn apply<S: Clone>(
    base: &Schedule,
    plan: &PlanningPlan<S>,
    fences: &[Fence],
    legs: &BTreeSet<Edge>,
    refused: &Schedule,
) -> Result<Settled<S>, Box<Refused>> {
    let mut schedule = base.clone();
    for fence in fences {
        if let Fence::Leg {
            before,
            after,
            reason,
            ..
        } = *fence
        {
            schedule.edge(before, after, Source::Catalog, reason);
        }
    }
    let blocked = |before, after, fence| match base.sequence() {
        Ok(_) => Refused {
            error: FinishError::FenceBlocked {
                fence,
                earlier: label(plan, before),
                later: label(plan, after),
            },
            circle: None,
        },
        Err(error) => Refused {
            circle: circle(&error),
            error: cycle(plan, error, legs),
        },
    };
    for edge in schedule.constraints().iter().filter(|e| e.before > e.after) {
        if let Some(fence) = fences.iter().find_map(|fence| fence.crossed_by(edge)) {
            return Err(Box::new(blocked(edge.before, edge.after, fence)));
        }
    }
    retain_other_steps(&mut schedule, plan.changes.len(), refused.constraints());
    // The one copy settlement takes; the caller keeps the plan for the
    // search and its diagnostics.
    schedule
        .settle_projected(plan.clone())
        .map_err(|error| {
            let circle = circle(&error);
            if let Refusal::Cycle { members, .. } = &error {
                for fence in fences {
                    if let Fence::Leg {
                        name,
                        before,
                        after,
                        ..
                    } = *fence
                        && members.contains(&before)
                        && members.contains(&after)
                    {
                        return Refused {
                            circle,
                            ..blocked(after, before, name)
                        };
                    }
                }
            }
            Refused {
                circle,
                error: cycle(plan, error, legs),
            }
        })
        .map_err(Box::new)
}

/// `legs` are the lifetime legs. A refused circle says why each of its legs
/// holds, or nothing shows what stands against the order of the writers' ids
/// (DEC-2993.13).
fn cycle<S>(plan: &PlanningPlan<S>, error: Refusal, legs: &BTreeSet<Edge>) -> FinishError {
    let Refusal::Cycle { edges, remedy, .. } = error else {
        return FinishError::Cycle(error.describe(plan.changes()));
    };
    let reasons: Vec<_> = edges
        .iter()
        .map(|edge| {
            let before = label(plan, edge.before);
            let after = label(plan, edge.after);
            let lifetime: Vec<_> = legs
                .iter()
                .filter(|leg| {
                    (leg.before, leg.after, leg.source) == (edge.before, edge.after, edge.source)
                })
                .filter_map(|leg| leg.because.explain_binding())
                .collect();
            if edge.source == Source::Declared {
                format!("{before} must run before {after} because the plan declares a dependency")
            } else if lifetime.is_empty() {
                format!("{before} must run before {after}")
            } else {
                let reasons = lifetime.join(", and ");
                format!("{before} must run before {after} because {reasons}")
            }
        })
        .chain(remedy)
        .collect();
    FinishError::Cycle(reasons.join(". "))
}
