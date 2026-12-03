use super::{Constraint, Fence, FinishError, OrderReason, PlanningPlan, Schedule, Source, label};
use crate::order::Refusal;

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

    pub(super) fn crossed_by(&self, edge: &Constraint) -> Option<&'static str> {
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

fn retain_other_steps(schedule: &mut Schedule, steps: usize) {
    let mut outgoing = vec![Vec::new(); steps];
    let mut pending = Vec::new();
    for edge in schedule.constraints() {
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

/// The accepted legs, which every repair keeps.
pub(super) fn legs(schedule: &mut Schedule, fences: &[Fence]) {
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
}

pub(super) fn apply<S: Clone>(
    base: Schedule,
    plan: PlanningPlan<S>,
    fences: &[Fence],
) -> Result<PlanningPlan<S>, FinishError> {
    let mut schedule = base.clone();
    legs(&mut schedule, fences);
    let blocked = |before, after, fence| match base.sequence() {
        Ok(_) => FinishError::FenceBlocked {
            fence,
            earlier: label(&plan, before),
            later: label(&plan, after),
        },
        Err(error) => cycle(&plan, error),
    };
    for edge in schedule.constraints().iter().filter(|e| e.before > e.after) {
        if let Some(fence) = fences.iter().find_map(|fence| fence.crossed_by(edge)) {
            return Err(blocked(edge.before, edge.after, fence));
        }
    }
    retain_other_steps(&mut schedule, plan.changes.len());
    schedule
        .settle_projected(plan.clone())
        .map(|done| done.changes)
        .map_err(|error| {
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
                        return blocked(after, before, name);
                    }
                }
            }
            cycle(&plan, error)
        })
}

fn cycle<S>(plan: &PlanningPlan<S>, error: Refusal) -> FinishError {
    let Refusal::Cycle { edges, remedy, .. } = error else {
        return FinishError::Cycle(error.describe(plan.changes()));
    };
    let reasons: Vec<_> = edges
        .iter()
        .map(|edge| {
            let before = label(plan, edge.before);
            let after = label(plan, edge.after);
            if edge.source == Source::Declared {
                format!("{before} must run before {after} because the plan declares a dependency")
            } else if matches!(edge.source, Source::AnyRemover(_)) {
                format!("{before} (or another remover) must run before {after}")
            } else {
                format!("{before} must run before {after}")
            }
        })
        .chain(remedy)
        .collect();
    FinishError::Cycle(reasons.join(". "))
}
