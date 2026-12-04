//! The search for another writer order after the final repair is refused
//! (DEC-3250.1).
//!
//! No pass knows an order may give way. A candidate is the refused graph with
//! some items changed; it is settled by the ordinary repair behind the same
//! fences, and the unchanged final check judges what settles.

use std::collections::{BTreeMap, BTreeSet};

use pbps_model::operation::{Effects, ObjectKey, Operation, OperationId, Resource};

use super::{
    Constraint, Fence, FinishError, PlanningPlan, Schedule, Source, Stage, assemble, constrains,
    repair,
};
use crate::order::{Because, Edge, lifetime};

/// How many candidates are settled before the search gives up.
const BUDGET: usize = 256;

/// The items one candidate changes.
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord)]
struct Candidate {
    /// Two writers of one instance that no longer keep the order of their ids.
    pairs: BTreeSet<(Resource, usize, usize)>,
    /// For a pin, by its place in the list, the remover that answers it
    /// instead of the lowest.
    pins: BTreeMap<usize, usize>,
}

/// What a candidate is made from.
#[derive(Debug)]
pub(super) struct Relaxation {
    fixed: Schedule,
    /// The graph's edges and its lifetime legs.
    edges: BTreeSet<Edge>,
    operations: Vec<Operation>,
    stage: Stage,
    items: lifetime::Relaxable,
}

impl Relaxation {
    pub(super) fn new(
        fixed: Schedule,
        edges: BTreeSet<Edge>,
        operations: &[Operation],
        effects: &[Effects],
        stage: Stage,
    ) -> Self {
        let items = lifetime::relaxable(operations, effects, &edges);
        Self {
            fixed,
            edges,
            operations: operations.to_vec(),
            stage,
            items,
        }
    }

    /// The remover a pin waits for under `candidate`.
    fn remover(&self, candidate: &Candidate, pin: usize) -> usize {
        candidate
            .pins
            .get(&pin)
            .copied()
            .unwrap_or(self.items.pins[pin].lowest)
    }

    /// The order the writers of one instance still keep: every pair the
    /// candidate did not give up, less those that follow from two others.
    fn kept_writers(&self, candidate: &Candidate, resource: &Resource) -> Vec<(usize, usize)> {
        let writers = &self.items.chains[resource];
        let given_up: BTreeSet<(usize, usize)> = candidate
            .pairs
            .iter()
            .filter(|(r, ..)| r == resource)
            .map(|&(_, before, after)| (before, after))
            .collect();
        let kept = |a: usize, b: usize| !given_up.contains(&(writers[a], writers[b]));
        let mut out = Vec::new();
        for a in 0..writers.len() {
            // Each pair given up spoils at most one writer between two, so a
            // pair further apart than this always follows from two others.
            for b in a + 1..writers.len().min(a + given_up.len() + 2) {
                if kept(a, b) && !(a + 1..b).any(|k| kept(a, k) && kept(k, b)) {
                    out.push((writers[a], writers[b]));
                }
            }
        }
        out
    }

    /// The resources whose writers `candidate` reorders.
    fn rechained(candidate: &Candidate) -> BTreeSet<&Resource> {
        candidate.pairs.iter().map(|(r, ..)| r).collect()
    }

    /// The steps and keys whose pin edges `candidate` changes.
    fn repinned<'a>(&'a self, candidate: &Candidate) -> BTreeSet<(usize, &'a ObjectKey)> {
        candidate
            .pins
            .keys()
            .map(|&at| (self.items.pins[at].step, &self.items.pins[at].key))
            .collect()
    }

    /// The refused graph with the candidate's items changed.
    fn edges_of(&self, candidate: &Candidate) -> BTreeSet<Edge> {
        let rechained = Self::rechained(candidate);
        let repinned = self.repinned(candidate);
        let mut edges: BTreeSet<Edge> = self
            .edges
            .iter()
            .filter(|e| {
                !matches!(&e.because, Because::WriteWrite(r) if rechained.contains(r))
                    && !matches!(&e.because, Because::Frees(k) if repinned.contains(&(e.after, k)))
            })
            .cloned()
            .collect();
        let mut add = |before, after, source, because| {
            edges.insert(Edge {
                before,
                after,
                source,
                because,
            });
        };
        for &resource in &rechained {
            for (before, after) in self.kept_writers(candidate, resource) {
                add(
                    before,
                    after,
                    Source::Effect,
                    Because::WriteWrite(resource.clone()),
                );
            }
        }
        // Every requirement of that step on that key keeps a remover of its own.
        for (at, pin) in self.items.pins.iter().enumerate() {
            if repinned.contains(&(pin.step, &pin.key)) {
                add(
                    self.remover(candidate, at),
                    pin.step,
                    Source::Effect,
                    Because::Frees(pin.key.clone()),
                );
            }
        }
        // Any remover of a changed object may now run first, so what read the
        // object before the lowest one reads it before each. This only adds
        // order.
        let changed: BTreeSet<&ObjectKey> = rechained
            .iter()
            .map(|r| r.key())
            .chain(repinned.iter().map(|&(_, key)| key))
            .collect();
        for key in changed {
            let Some(removers) = self.items.removers.get(key) else {
                continue;
            };
            for read in &self.edges {
                if read.after == removers[0]
                    && matches!(&read.because, Because::Removes(k) if k == key)
                {
                    for &remover in removers.iter().filter(|&&r| r != read.before) {
                        add(read.before, remover, read.source, read.because.clone());
                    }
                }
            }
        }
        edges
    }

    fn schedule(&self, candidate: &Candidate) -> Schedule {
        assemble(
            &self.fixed,
            &self.edges_of(candidate),
            &self.operations,
            self.stage,
        )
    }

    /// Whether every edge the candidate did not give up, and every pair that
    /// bridges what it did, runs forward in `sequence`. The final check takes
    /// ids from positions, so it cannot see two value writes that changed
    /// places.
    fn keeps(&self, candidate: &Candidate, sequence: &[usize]) -> bool {
        let mut position = vec![0; sequence.len()];
        for (at, &from) in sequence.iter().enumerate() {
            position[from] = at;
        }
        let forward = |before: usize, after: usize| position[before] < position[after];
        let repinned = self.repinned(candidate);
        let gave_up = |e: &Edge| {
            matches!(&e.because, Because::WriteWrite(r)
                if candidate.pairs.contains(&(r.clone(), e.before, e.after)))
                || matches!(&e.because, Because::Frees(k)
                if repinned.contains(&(e.after, k))
                    && !self.items.pins.iter().enumerate().any(|(at, pin)| {
                        (pin.step, &pin.key) == (e.after, k)
                            && self.remover(candidate, at) == e.before
                    }))
        };
        self.edges
            .iter()
            .filter(|e| constrains(&self.operations, e, self.stage) && !gave_up(e))
            .all(|e| forward(e.before, e.after))
            && Self::rechained(candidate).into_iter().all(|resource| {
                self.kept_writers(candidate, resource)
                    .into_iter()
                    .all(|(before, after)| forward(before, after))
            })
    }

    /// The candidates one change away that touch an item in `circle`, in the
    /// order of the ids of the edge each changes.
    fn children(&self, candidate: &Candidate, circle: &[Constraint]) -> Vec<Candidate> {
        let stands = |e: &Edge| {
            let reason = crate::order::schedule::reason(e, &self.operations);
            circle.iter().any(|c| {
                (c.before, c.after, c.source, c.reason) == (e.before, e.after, e.source, reason)
            })
        };
        let id = |at: usize| self.operations[at].id();
        let mut out: Vec<((OperationId, OperationId), Candidate)> = Vec::new();
        for edge in self.edges_of(candidate) {
            if let Because::WriteWrite(resource) = &edge.because
                && self.items.chains.contains_key(resource)
                && stands(&edge)
            {
                let mut child = candidate.clone();
                child
                    .pairs
                    .insert((resource.clone(), edge.before, edge.after));
                out.push(((id(edge.before), id(edge.after)), child));
            }
        }
        for (at, pin) in self.items.pins.iter().enumerate() {
            // Pins with the same choices change together: one alone leaves
            // the others' edges in place, so their subsets differ in nothing
            // the order can use, and would spend the budget. The final check
            // still verifies each requirement on its own.
            let alike = |other: &lifetime::Pin| {
                (other.step, &other.key, other.lowest, &other.eligible)
                    == (pin.step, &pin.key, pin.lowest, &pin.eligible)
            };
            if self.items.pins[..at].iter().any(alike) {
                continue;
            }
            let group: Vec<usize> = (at..self.items.pins.len())
                .filter(|&other| alike(&self.items.pins[other]))
                .collect();
            let now = self.remover(candidate, at);
            let edge = Edge {
                before: now,
                after: pin.step,
                source: Source::Effect,
                because: Because::Frees(pin.key.clone()),
            };
            if !stands(&edge) {
                continue;
            }
            // Another remover takes its place. A requirement is never left
            // with none.
            for &other in pin.eligible.iter().filter(|&&other| other != now) {
                let mut child = candidate.clone();
                for &member in &group {
                    if other == pin.lowest {
                        child.pins.remove(&member);
                    } else {
                        child.pins.insert(member, other);
                    }
                }
                out.push(((id(now), id(pin.step)), child));
            }
        }
        out.sort_by_key(|(ids, _)| *ids);
        out.into_iter().map(|(_, child)| child).collect()
    }
}

/// Candidates not yet settled, fewest changes first and then in the order they
/// were found.
#[derive(Default)]
struct Queue {
    seen: BTreeSet<Candidate>,
    waiting: BTreeMap<(usize, usize), Candidate>,
}

impl Queue {
    fn extend(&mut self, candidates: Vec<Candidate>) {
        for candidate in candidates {
            if self.seen.insert(candidate.clone()) {
                let changes = candidate.pairs.len() + candidate.pins.len();
                self.waiting.insert((changes, self.seen.len()), candidate);
            }
        }
    }
}

/// Looks for the order with the fewest changes that settles and passes
/// `certify`. Where there is none, the first refusal stands unchanged.
///
/// `relaxation` exists only when the plan states a lifetime leg (#3250 §2).
/// Then every refused component is searched, whatever closed it: the items
/// are by-id orders of objects a lifetime fact names, which carry no meaning
/// of their own, and the unchanged final check alone decides what stands
/// (DEC-3250.1). A second rule beside the check about which items a leg
/// justifies kept refusing valid plans or relaxing others (#3303).
pub(super) fn search<S: Clone>(
    refused: repair::Refused,
    relaxation: Option<Relaxation>,
    plan: &PlanningPlan<S>,
    original: &Schedule,
    fences: &[Fence],
    legs: &BTreeSet<Edge>,
    mut certify: impl FnMut(PlanningPlan<S>) -> Result<PlanningPlan<S>, FinishError>,
) -> Result<PlanningPlan<S>, FinishError> {
    let repair::Refused { error, circle } = refused;
    let (Some(relaxation), Some(circle)) = (relaxation, circle) else {
        return Err(error);
    };
    let mut queue = Queue::default();
    queue.seen.insert(Candidate::default());
    queue.extend(relaxation.children(&Candidate::default(), &circle));
    let mut settled_candidates = 0;
    while let Some((_, candidate)) = queue.waiting.pop_first() {
        if settled_candidates == BUDGET {
            return Err(FinishError::Search(Box::new(error), BUDGET));
        }
        settled_candidates += 1;
        let schedule = relaxation.schedule(&candidate);
        match repair::apply(&schedule, plan.clone(), fences, legs, original) {
            Ok(settled) => {
                if relaxation.keeps(&candidate, &settled.sequence)
                    && let Ok(done) = certify(settled.changes)
                {
                    return Ok(done);
                }
            }
            Err(refused) => {
                if let Some(circle) = refused.circle {
                    queue.extend(relaxation.children(&candidate, &circle));
                }
            }
        }
    }
    Err(error)
}

#[cfg(test)]
#[path = "relax_tests.rs"]
mod tests;
