//! The search for another writer order after the final repair is refused
//! (DEC-3250.1).
//!
//! No pass knows an order may give way. A candidate is the refused graph with
//! some items changed; it is settled by the ordinary repair behind the same
//! fences, and the unchanged final check judges what settles.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};

use pbps_model::module::ModuleDeps;
use pbps_model::operation::{Effects, ObjectKey, Operation, OperationId, Operations, Resource};

use super::{
    Baseline, Checks, Fence, FinishError, PlanningPlan, Schedule, Source, Stage, assemble,
    constrains, repair,
};
use crate::order::edges::{Choices, graph_indexed};
use crate::order::{Because, Edge, Shadowed, lifetime};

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
    /// For a reader the builder leaves unordered, by its place in the list,
    /// the creator it follows, if any, and the remover it precedes, if any;
    /// never neither (#3316). With no creator it reads what stood before.
    readers: BTreeMap<usize, (Option<usize>, Option<usize>)>,
    /// For a release gap, by its pin's place in the list, the creator that
    /// ends the gap (#3316). Kept apart from the remover groups, so that an
    /// `Absent` and a gap on one object still change their remover together.
    ends: BTreeMap<usize, usize>,
}

/// What the final check found, kept for a search the repair may need. It is
/// moved out of the check, never copied, and the search is built from it only
/// once the plain repair refuses a cycle: a plan that settles pays for
/// nothing (#3293).
#[derive(Debug)]
pub(super) struct Seed {
    pub(super) fixed: Schedule,
    /// The graph's edges, without the legs.
    pub(super) edges: BTreeSet<Edge>,
    pub(super) operations: Operations,
    pub(super) analysis: Shadowed,
    pub(super) baseline: Baseline,
    pub(super) stage: Stage,
}

impl Seed {
    pub(super) fn relaxation<'a>(
        &'a self,
        legs: &'a BTreeSet<Edge>,
        modules: &'a ModuleDeps,
    ) -> Relaxation<'a> {
        let inputs = Inputs {
            edges: self.edges.union(legs).cloned().collect(),
            legs,
            operations: self.operations.as_slice(),
            // The check read every step's effects, or it refused.
            effects: self.analysis.effects_with_unread().0,
            baseline: &self.baseline,
            modules,
        };
        Relaxation::new(&self.fixed, inputs, self.stage)
    }
}

/// What a candidate is made from.
#[derive(Debug)]
pub(super) struct Relaxation<'a> {
    fixed: &'a Schedule,
    /// The graph's edges and its lifetime legs.
    edges: BTreeSet<Edge>,
    legs: &'a BTreeSet<Edge>,
    operations: &'a [Operation],
    effects: &'a [Effects],
    baseline: &'a Baseline,
    modules: &'a ModuleDeps,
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

impl<'a> Relaxation<'a> {
    pub(super) fn new(fixed: &'a Schedule, inputs: Inputs<'a>, stage: Stage) -> Self {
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
            legs: inputs.legs,
            operations: inputs.operations,
            effects: inputs.effects,
            baseline: inputs.baseline,
            modules: inputs.modules,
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
    fn edges_of(&self, candidate: &Candidate) -> Cow<'_, BTreeSet<Edge>> {
        if candidate == &Candidate::default() {
            return Cow::Borrowed(&self.edges);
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
        let between = self
            .items
            .readers
            .iter()
            .enumerate()
            .filter_map(|(at, reader)| {
                let chosen = candidate.readers.get(&at)?;
                Some(((reader.step, reader.number), *chosen))
            })
            .collect();
        let ends = self
            .items
            .pins
            .iter()
            .enumerate()
            .filter_map(|(at, pin)| {
                let end = candidate.ends.get(&at)?;
                Some(((pin.step, pin.number), *end))
            })
            .collect();
        let choices = Choices {
            answers,
            reordered,
            between,
            ends,
        };
        // The legs do not depend on the choices; they are the refused graph's.
        let graph = graph_indexed(
            self.operations,
            self.effects,
            self.baseline,
            self.modules,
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
        Cow::Owned(edges)
    }

    /// `edges` are the candidate's, from `edges_of`: one graph a candidate.
    fn schedule(&self, edges: &BTreeSet<Edge>) -> Schedule {
        assemble(self.fixed.clone(), edges, self.operations, self.stage)
    }

    /// Whether every edge of the candidate's graph, the pairs that bridge what
    /// it gave up among them, runs forward in `sequence`. The final check
    /// takes ids from positions, so it cannot see two value writes that
    /// changed places.
    fn keeps(&self, edges: &BTreeSet<Edge>, sequence: &[usize]) -> bool {
        let mut position = vec![0; sequence.len()];
        for (at, &from) in sequence.iter().enumerate() {
            position[from] = at;
        }
        edges
            .iter()
            .filter(|e| constrains(self.operations, e, self.stage))
            .all(|e| position[e.before] < position[e.after])
    }

    /// Hands `each` every change one step away from `candidate`, with the
    /// ids of the edge it changes, which order it. `edges` are the
    /// candidate's. A refused circle does not pick the items: the change a
    /// valid order needs can lie off it, on a fact the check sees and the
    /// circle does not (#3313).
    ///
    /// A change is described, not built, and none is kept here: the queue
    /// keeps only what it can still settle (#3293, #3327). Reader choices
    /// only add edges, so they cannot open the cycle of a candidate that did
    /// not settle; they are offered only once one has (#3331).
    fn describe(
        &self,
        candidate: &Candidate,
        edges: &BTreeSet<Edge>,
        settled: bool,
        mut each: impl FnMut((OperationId, OperationId), Change),
    ) {
        let reordered = self.reordered(candidate);
        let id = |at: usize| self.operations[at].id();
        // The writer orders of one pair of steps give way together, as pins
        // with the same choices do: one alone leaves the others ordering the
        // same two steps, and their subsets would spend the budget.
        // Edges are ordered by their steps first, so one pair's writer edges
        // come together and each group is handed on as it ends (#3327).
        let mut writers = edges
            .iter()
            .filter_map(|edge| {
                let Because::WriteWrite(resource) = &edge.because else {
                    return None;
                };
                self.items.chains.contains_key(resource).then_some((
                    edge.before,
                    edge.after,
                    resource,
                ))
            })
            .peekable();
        while let Some((before, after, first)) = writers.next() {
            let mut resources = vec![first.clone()];
            while let Some((.., resource)) = writers.next_if(|&(b, a, _)| (b, a) == (before, after))
            {
                resources.push(resource.clone());
            }
            each(
                (id(before), id(after)),
                Change::Writers {
                    before,
                    after,
                    resources,
                },
            );
        }
        for (at, pin) in self.items.pins.iter().enumerate() {
            if self.leader[at] != at {
                continue;
            }
            let now = self.remover(candidate, &reordered, at);
            // Another remover takes its place. A requirement is never left
            // with none. It is stated explicitly: what an absent choice means
            // depends on whether the object's removers are reordered.
            for &other in pin.eligible.iter().filter(|&&other| other != now) {
                each((id(now), id(pin.step)), Change::Remover { pin: at, other });
            }
        }
        let readers = if settled {
            &self.items.readers[..]
        } else {
            &[]
        };
        for (at, reader) in readers.iter().enumerate() {
            // The builder reads a choice only where it finds the reader
            // unordered: a reader that removes first is not, until the
            // object's removers are reordered.
            if reader.removes_first && !reordered.contains(&reader.key) {
                continue;
            }
            let now = candidate.readers.get(&at).copied();
            let creators = std::iter::once(None).chain(reader.creators.iter().map(|&c| Some(c)));
            for creator in creators {
                let removers = reader.removers.iter().map(|&r| Some(r));
                for remover in std::iter::once(None).chain(removers) {
                    // A step that both makes and ends the object cannot be
                    // on both sides of the reader.
                    let possible = match (creator, remover) {
                        (None, None) => false,
                        (Some(creator), Some(remover)) => creator != remover,
                        _ => true,
                    };
                    if possible && now != Some((creator, remover)) {
                        // Ordered by the edge it adds first, as every change.
                        let ids = match (creator, remover) {
                            (Some(creator), _) => (id(creator), id(reader.step)),
                            (None, remover) => {
                                (id(reader.step), id(remover.unwrap_or(reader.step)))
                            }
                        };
                        each(
                            ids,
                            Change::Reader {
                                reader: at,
                                creator,
                                remover,
                            },
                        );
                    }
                }
            }
        }
        for (at, pin) in self.items.pins.iter().enumerate() {
            // One successor is what the builder already gives.
            if pin.successors.len() < 2 {
                continue;
            }
            let now = candidate.ends.get(&at).copied();
            // The step that opens the gap cannot end it: the builder would
            // then drop both of the gap's edges (#3331).
            let opener = self.remover(candidate, &reordered, at);
            for &end in pin
                .successors
                .iter()
                .filter(|&&end| now != Some(end) && end != opener)
            {
                each((id(pin.step), id(end)), Change::End { pin: at, end });
            }
        }
    }

    /// Every change `describe` hands out, in the order the queue ranks them.
    #[cfg(test)]
    fn children(
        &self,
        candidate: &Candidate,
        edges: &BTreeSet<Edge>,
        settled: bool,
    ) -> Vec<Change> {
        let mut out = Vec::new();
        self.describe(candidate, edges, settled, |ids, change| {
            out.push((ids, change))
        });
        out.sort_by_key(|(ids, _)| *ids);
        out.into_iter().map(|(_, change)| change).collect()
    }
}

/// One change to a candidate.
#[derive(Debug, Clone)]
enum Change {
    /// The writer orders between two steps give way.
    Writers {
        before: usize,
        after: usize,
        resources: Vec<Resource>,
    },
    /// The pin group led by `pin` waits for `other`.
    Remover { pin: usize, other: usize },
    /// A reader follows `creator` and precedes `remover`.
    Reader {
        reader: usize,
        creator: Option<usize>,
        remover: Option<usize>,
    },
    /// The release gap of the pin at `pin` ends at `end`.
    End { pin: usize, end: usize },
}

impl Candidate {
    /// A pair of steps is one change, however many resources order it.
    fn changes(&self) -> usize {
        self.steps().len() + self.pins.len() + self.readers.len() + self.ends.len()
    }

    fn with(&self, change: &Change) -> Self {
        let mut child = self.clone();
        match change {
            Change::Writers {
                before,
                after,
                resources,
            } => {
                for resource in resources {
                    child.pairs.insert((resource.clone(), *before, *after));
                }
            }
            Change::Remover { pin, other } => {
                child.pins.insert(*pin, *other);
            }
            Change::Reader {
                reader,
                creator,
                remover,
            } => {
                child.readers.insert(*reader, (*creator, *remover));
            }
            Change::End { pin, end } => {
                child.ends.insert(*pin, *end);
            }
        }
        child
    }

    /// The pairs of steps whose writer orders gave way.
    fn steps(&self) -> BTreeSet<(usize, usize)> {
        self.pairs.iter().map(|&(_, b, a)| (b, a)).collect()
    }

    /// Whether `self.with(change)` makes one change more, without building
    /// it. `steps` are `self.steps()`, computed once for every child.
    fn grows(&self, steps: &BTreeSet<(usize, usize)>, change: &Change) -> bool {
        match change {
            Change::Writers { before, after, .. } => !steps.contains(&(*before, *after)),
            Change::Remover { pin, .. } => !self.pins.contains_key(pin),
            Change::Reader { reader, .. } => !self.readers.contains_key(reader),
            Change::End { pin, .. } => !self.ends.contains_key(pin),
        }
    }
}

/// Candidates not yet settled, fewest changes first and then in the order they
/// were found.
#[derive(Default)]
struct Queue {
    seen: BTreeSet<Candidate>,
    waiting: BTreeMap<(usize, usize), Candidate>,
    found: usize,
    /// How many candidates were ever built, and the most one expansion held
    /// at once, for the tests of the bound.
    built: usize,
    held: usize,
}

impl Queue {
    /// Adds `parent`'s children not seen before, keeping only as many as can
    /// still be settled: the rest come after them in the order and would
    /// never be tried. `describe` hands out each change with a key; the
    /// children rank by (changes, key, the order described), which is the
    /// order a sorted list of them gave.
    ///
    /// The changes are ranked before any candidate is built, against the
    /// candidates already waiting: a pass keeps the best that can still find
    /// a place, then builds those alone. A child already seen leaves its
    /// place empty, and another pass takes the changes that rank after the
    /// last one built, with spare room that doubles each time. `describe`
    /// must hand out the same changes each time. So one expansion holds at
    /// most `room` descriptions plus twice the seen children it meets, and
    /// builds only the children it keeps and the seen ones ranked before
    /// them (#3293, #3327).
    fn expand<K: Ord + Clone>(
        &mut self,
        parent: &Candidate,
        room: usize,
        mut describe: impl FnMut(&mut dyn FnMut(K, Change)),
    ) {
        let steps = parent.steps();
        let base = parent.changes();
        // A new child ranks after every waiting candidate with as few changes
        // or fewer, since it is found after them, and before the rest.
        let ahead_of = |changes: usize| self.waiting.range(..(changes + 1, 0)).count();
        let ahead = [ahead_of(base), ahead_of(base + 1)];
        // Every child makes as many changes as its parent or more, so when
        // the room is already taken by candidates ranked ahead of the
        // parent's own count, none can enter: nothing is described
        // (adversarial review of #3334).
        if ahead[0] >= room {
            return;
        }
        let mut kept: Vec<(usize, Candidate)> = Vec::new();
        let mut taken: BTreeSet<Candidate> = BTreeSet::new();
        let mut after: Option<(usize, K, usize)> = None;
        // Room beyond the places, for children found already seen: it doubles
        // with each pass that met one, so a run of seen siblings costs as many
        // passes as its length's logarithm.
        let mut spare = 0;
        loop {
            let mut best: BTreeMap<(usize, K, usize), Change> = BTreeMap::new();
            let mut described = 0;
            let mut more = false;
            let before = kept.len();
            let held = &mut self.held;
            describe(&mut |key, change| {
                let changes = base + usize::from(parent.grows(&steps, &change));
                let place = (changes, key, described);
                described += 1;
                if after.as_ref().is_some_and(|after| place <= *after) {
                    return;
                }
                // The last kept must still find a place behind what ranks
                // before it: waiting candidates, children kept, and the rest
                // of this pass. Room is made before the change goes in, so a
                // pass never holds more than its bound, not even for an
                // instant (#3336): while the worst of the pass with this
                // change in it would find no place, it leaves, and when this
                // change is that worst, it never enters.
                loop {
                    let (worst, entering) = match best.last_key_value() {
                        Some((last, _)) if *last > place => (last.0, false),
                        _ => (place.0, true),
                    };
                    if ahead[worst - base] + before + best.len() < room + spare {
                        break;
                    }
                    more = true;
                    if entering {
                        return;
                    }
                    best.pop_last();
                }
                best.insert(place, change);
                *held = (*held).max(best.len());
            });
            let Some(last) = best.last_key_value().map(|(last, _)| last.clone()) else {
                break;
            };
            let mut met = 0;
            let mut filled = false;
            for ((changes, ..), change) in best {
                // The spare room is for children found seen; once the kept
                // ones fill every place this rank can have, the rest of the
                // pass would never enter, so none of it is built. An
                // expansion so builds only the children it keeps and the
                // seen ones ranked before them.
                if ahead[changes - base] + kept.len() >= room {
                    filled = true;
                    break;
                }
                let child = parent.with(&change);
                self.built += 1;
                if !self.seen.contains(&child) && taken.insert(child.clone()) {
                    kept.push((changes, child));
                } else {
                    met += 1;
                }
            }
            // Done when nothing ranked after these, when they filled every
            // place they could, or when no change ranked after the last one
            // built can find a place: those make as many changes or more, so
            // as many waiting candidates rank ahead of them.
            if filled || !more || met == 0 || ahead[last.0 - base] + kept.len() >= room {
                break;
            }
            spare = 2 * spare + met;
            after = Some(last);
        }
        for (changes, child) in kept {
            let place = (changes, self.found + 1);
            if self.waiting.len() >= room
                && self
                    .waiting
                    .last_key_value()
                    .is_none_or(|(last, _)| place > *last)
            {
                continue;
            }
            self.seen.insert(child.clone());
            self.found += 1;
            self.waiting.insert(place, child);
            while self.waiting.len() > room {
                if let Some((_, dropped)) = self.waiting.pop_last() {
                    self.seen.remove(&dropped);
                }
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
    relaxation: Option<Relaxation<'_>>,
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
    let root = Candidate::default();
    queue.seen.insert(root.clone());
    // One more than the budget, so that a queue left over says the budget,
    // not the space, ran out.
    // The root is the refused order: it did not settle.
    let edges = relaxation.edges_of(&root);
    queue.expand(&root, BUDGET + 1, |each| {
        relaxation.describe(&root, &edges, false, each);
    });
    let mut settled_candidates = 0;
    while let Some((_, candidate)) = queue.waiting.pop_first() {
        if settled_candidates == BUDGET {
            return Err(FinishError::Search(Box::new(error), BUDGET));
        }
        settled_candidates += 1;
        // One graph a candidate, for its schedule, its assertion and its
        // children.
        let edges = relaxation.edges_of(&candidate);
        let schedule = relaxation.schedule(&edges);
        let repaired = repair::apply(&schedule, plan, fences, legs, original);
        let settled = repaired.is_ok();
        if let Ok(repaired) = repaired
            && relaxation.keeps(&edges, &repaired.sequence)
            && let Ok(done) = certify(repaired.changes)
        {
            return Ok(done);
        }
        // Every item is a child, not only the circle's: the circle shows what
        // is refused now, not what the check will refuse after it gives way
        // (#3313). A candidate that settles and fails the check is expanded
        // too: one change can open the cycle while the check needs a second
        // (#3293).
        let room = BUDGET + 1 - settled_candidates;
        queue.expand(&candidate, room, |each| {
            relaxation.describe(&candidate, &edges, settled, each);
        });
    }
    Err(error)
}

#[cfg(test)]
#[path = "relax_tests.rs"]
mod tests;
