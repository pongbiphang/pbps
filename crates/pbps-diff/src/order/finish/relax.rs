//! The search for another writer order after the final repair is refused
//! (DEC-3250.1).
//!
//! No pass knows an order may give way. A candidate is the refused graph with
//! some items changed; it is settled by the ordinary repair behind the same
//! fences, and the unchanged final check judges what settles.

use std::collections::{BTreeMap, BTreeSet};

use pbps_model::module::ModuleDeps;
use pbps_model::operation::{Effects, ObjectKey, Operation, OperationId, Resource};

use super::{
    Baseline, Checks, Fence, FinishError, PlanningPlan, Schedule, Source, Stage, assemble,
    constrains, repair,
};
use crate::order::edges::{Choices, graph_indexed};
use crate::order::{Because, Edge, lifetime};

/// How many candidates are settled before the search gives up.
const BUDGET: usize = 256;

/// The items one candidate changes.
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord)]
struct Candidate {
    /// Two writers of one instance that no longer keep the order of their ids.
    pairs: BTreeSet<(Resource, usize, usize)>,
    /// For a group of pins with the same choices, by the place of its first
    /// in the list, the remover that answers all of them. A group is one
    /// change, however many requirements it holds.
    pins: BTreeMap<usize, usize>,
}

/// What a candidate is made from.
#[derive(Debug)]
pub(super) struct Relaxation {
    fixed: Schedule,
    /// The graph's edges and its lifetime legs.
    edges: BTreeSet<Edge>,
    legs: BTreeSet<Edge>,
    operations: Vec<Operation>,
    effects: Vec<Effects>,
    baseline: Baseline,
    modules: ModuleDeps,
    stage: Stage,
    items: lifetime::Relaxable,
    /// For each pin, the first pin with the same choices. Pins with the same
    /// choices change together: one alone leaves the others' edges in place,
    /// so their subsets differ in nothing the order can use, and would spend
    /// the budget. The final check still verifies each requirement.
    leader: Vec<usize>,
}

/// What the refused graph was built from.
pub(super) struct Inputs<'a> {
    pub(super) edges: BTreeSet<Edge>,
    pub(super) legs: &'a BTreeSet<Edge>,
    pub(super) operations: &'a [Operation],
    pub(super) effects: &'a [Effects],
    pub(super) baseline: &'a Baseline,
    pub(super) modules: &'a ModuleDeps,
}

impl Relaxation {
    pub(super) fn new(fixed: Schedule, inputs: Inputs<'_>, stage: Stage) -> Self {
        let items = lifetime::relaxable(inputs.operations, inputs.effects, &inputs.edges);
        let mut first = BTreeMap::new();
        let leader = items
            .pins
            .iter()
            .enumerate()
            .map(|(at, pin)| {
                let choices = (pin.step, &pin.key, pin.original, pin.lowest, &pin.eligible);
                *first.entry(choices).or_insert(at)
            })
            .collect();
        Self {
            fixed,
            edges: inputs.edges,
            legs: inputs.legs.clone(),
            operations: inputs.operations.to_vec(),
            effects: inputs.effects.to_vec(),
            baseline: inputs.baseline.clone(),
            modules: inputs.modules.clone(),
            stage,
            items,
            leader,
        }
    }

    /// The objects whose removers `candidate` lets run in another order.
    fn reordered(&self, candidate: &Candidate) -> BTreeSet<ObjectKey> {
        Self::rechained(candidate)
            .into_iter()
            .map(|r| r.key().clone())
            .chain(
                candidate
                    .pins
                    .keys()
                    .map(|&at| self.items.pins[at].key.clone()),
            )
            .collect()
    }

    /// The remover a pin waits for in `candidate`'s graph: the one chosen,
    /// else the first that can answer once the removers may be reordered,
    /// else the one the builder gives it by id (#3292 round 14).
    fn remover(&self, candidate: &Candidate, reordered: &BTreeSet<ObjectKey>, pin: usize) -> usize {
        let item = &self.items.pins[pin];
        candidate
            .pins
            .get(&self.leader[pin])
            .copied()
            .unwrap_or(if reordered.contains(&item.key) {
                item.lowest
            } else {
                item.original
            })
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

    /// The candidate's graph. The builder derives every requirement's edges
    /// from the removers the candidate chose, so no rule of its is copied
    /// here (#3308). Only the by-id writer chain is the search's own.
    fn edges_of(&self, candidate: &Candidate) -> BTreeSet<Edge> {
        if candidate == &Candidate::default() {
            return self.edges.clone();
        }
        let rechained = Self::rechained(candidate);
        let reordered = self.reordered(candidate);
        let answers = self
            .items
            .pins
            .iter()
            .enumerate()
            .filter(|(_, pin)| reordered.contains(&pin.key))
            .map(|(at, pin)| {
                (
                    (pin.step, pin.number),
                    self.remover(candidate, &reordered, at),
                )
            })
            .collect();
        let choices = Choices { answers, reordered };
        // The legs do not depend on the choices; they are the refused graph's.
        let graph = graph_indexed(
            &self.operations,
            &self.effects,
            &self.baseline,
            &self.modules,
            Checks::ALL,
            &Ok(None),
            Some(&choices),
        );
        let mut edges: BTreeSet<Edge> = graph
            .edges
            .into_iter()
            .chain(self.legs.iter().cloned())
            .filter(|e| !matches!(&e.because, Because::WriteWrite(r) if rechained.contains(r)))
            .collect();
        for &resource in &rechained {
            for (before, after) in self.kept_writers(candidate, resource) {
                edges.insert(Edge {
                    before,
                    after,
                    source: Source::Effect,
                    because: Because::WriteWrite(resource.clone()),
                });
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

    /// Whether every edge of the candidate's graph, the pairs that bridge what
    /// it gave up among them, runs forward in `sequence`. The final check
    /// takes ids from positions, so it cannot see two value writes that
    /// changed places.
    fn keeps(&self, candidate: &Candidate, sequence: &[usize]) -> bool {
        let mut position = vec![0; sequence.len()];
        for (at, &from) in sequence.iter().enumerate() {
            position[from] = at;
        }
        self.edges_of(candidate)
            .iter()
            .filter(|e| constrains(&self.operations, e, self.stage))
            .all(|e| position[e.before] < position[e.after])
    }

    /// Every candidate one change away, in the order of the ids of the edge
    /// each changes. A refused circle does not pick the items: the change a
    /// valid order needs can lie off it, on a fact the check sees and the
    /// circle does not (#3313).
    fn children(&self, candidate: &Candidate) -> Vec<Candidate> {
        let reordered = self.reordered(candidate);
        let id = |at: usize| self.operations[at].id();
        let mut out: Vec<((OperationId, OperationId), Candidate)> = Vec::new();
        // The writer orders of one pair of steps give way together, as pins
        // with the same choices do: one alone leaves the others ordering the
        // same two steps, and their subsets would spend the budget.
        let mut between: BTreeMap<(usize, usize), Vec<Resource>> = BTreeMap::new();
        for edge in self.edges_of(candidate) {
            if let Because::WriteWrite(resource) = &edge.because
                && self.items.chains.contains_key(resource)
            {
                between
                    .entry((edge.before, edge.after))
                    .or_default()
                    .push(resource.clone());
            }
        }
        for ((before, after), resources) in between {
            let mut child = candidate.clone();
            for resource in resources {
                child.pairs.insert((resource, before, after));
            }
            out.push(((id(before), id(after)), child));
        }
        for (at, pin) in self.items.pins.iter().enumerate() {
            if self.leader[at] != at {
                continue;
            }
            let now = self.remover(candidate, &reordered, at);
            // Another remover takes its place. A requirement is never left
            // with none.
            for &other in pin.eligible.iter().filter(|&&other| other != now) {
                let mut child = candidate.clone();
                // Stated explicitly: what an absent choice means depends on
                // whether the object's removers are reordered.
                child.pins.insert(at, other);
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
    found: usize,
}

impl Queue {
    /// Adds the candidates not seen before, then keeps only as many as can
    /// still be settled: the rest come after them in the order and would
    /// never be tried, so holding them only costs memory (#3293).
    fn extend(&mut self, candidates: Vec<Candidate>, room: usize) {
        for candidate in candidates {
            if self.seen.insert(candidate.clone()) {
                // A pair of steps is one change, however many resources
                // order it.
                let steps: BTreeSet<(usize, usize)> =
                    candidate.pairs.iter().map(|&(_, b, a)| (b, a)).collect();
                let changes = steps.len() + candidate.pins.len();
                self.found += 1;
                self.waiting.insert((changes, self.found), candidate);
            }
        }
        while self.waiting.len() > room {
            if let Some((_, dropped)) = self.waiting.pop_last() {
                self.seen.remove(&dropped);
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
    let (Some(relaxation), Some(_)) = (relaxation, circle) else {
        return Err(error);
    };
    let mut queue = Queue::default();
    queue.seen.insert(Candidate::default());
    // One more than the budget, so that a queue left over says the budget,
    // not the space, ran out.
    queue.extend(relaxation.children(&Candidate::default()), BUDGET + 1);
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
            // Every item is a child, not only the circle's: the circle shows
            // what is refused now, not what the check will refuse after it
            // gives way (#3313). A candidate that settles and fails the check
            // ends its branch; a further change it would need is a child of
            // the refused candidate that makes it alone.
            Err(_) => {
                let room = BUDGET + 1 - settled_candidates;
                queue.extend(relaxation.children(&candidate), room);
            }
        }
    }
    Err(error)
}

#[cfg(test)]
#[path = "relax_tests.rs"]
mod tests;
