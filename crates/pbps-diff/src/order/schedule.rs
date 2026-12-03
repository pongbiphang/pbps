//! Settling a plan's order from its constraints (#1776 slice S3, #1956).
//!
//! [`Schedule::settle`] is Kahn's algorithm over the edges a caller states,
//! with the order the steps arrive in as the tie-break and nothing more
//! (DEC-1956.2). It returns the plan in that order and the
//! [`OrderingProof`] of the edges it kept, or a refusal that names what
//! cannot be ordered: a cycle with its members and the reason of each edge,
//! an obligation nothing meets, or an order a caller asked to keep that the
//! edges would reverse (DEC-1956.3).
//!
//! Every edge carries one sealed [`OrderReason`] beside its internal
//! [`Source`]. An effect edge's reason is [`reason`]'s exhaustive match over
//! the effect behind it, not its source (DEC-1956.1).
//!
//! The resolver, `order_after_releases` and the SQL Server computed-column
//! release order through it in every build, the resolver over the effects and
//! the others over their own edges. In tests and debug builds the verifier settles every observed order
//! over the full effect graph and requires the order it was given back: that
//! is how "every edge is respected" is checked (DEC-1956.3).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use pbps_model::ChangeSet;
use pbps_model::operation::{ObjectKey, Operation, Resource};
use pbps_model::resolver::{OrderEdge, OrderReason, OrderingProof};

use super::edges::{Because, Edge, Graph, Source};

/// One edge of a schedule: `before` runs before `after`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Constraint {
    /// Positions in the order the schedule was built over.
    pub before: usize,
    pub after: usize,
    /// Where the edge came from: internal, never sealed.
    pub source: Source,
    /// Why, in the sealed vocabulary.
    pub reason: OrderReason,
}

/// An order a caller keeps without stating every edge behind it: `before`
/// stays ahead of `after`, and an order that would reverse them is refused
/// with `refusal`, never repaired by moving `after` too.
///
/// It exists for what a pass knows a moved step must not pass, while the
/// edges that would let the later step move with it are not yet stated: name
/// slots (#1957) and lexical edges (#1967). Kept here rather than in the pass,
/// so the refusal is the schedule's (DEC-1956.3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Keep {
    pub before: usize,
    pub after: usize,
    pub refusal: String,
}

/// A requirement no step of the plan meets and the baseline does not, which
/// its caller refuses by name with the remedy it states (DEC-1956.3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Obligation {
    pub operation: usize,
    pub refusal: String,
}

pub(super) fn symbolic_obligation(
    issue: &super::membership::Problem,
    operations: &[Operation],
) -> Obligation {
    let operation = operations
        .iter()
        .position(|op| op.id() == issue.operation)
        .expect("a symbolic issue belongs to this operation collection");
    Obligation {
        operation,
        refusal: format!(
            "{}: {issue}",
            pbps_model::Text::from(operations[operation].change().subject()).shown()
        ),
    }
}

/// Why a schedule has no order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// An edge names a step the schedule does not have.
    Outside {
        before: usize,
        after: usize,
        steps: usize,
    },
    /// The plan handed to [`Schedule::settle`] is not the one the schedule
    /// was built over.
    Mismatch { steps: usize, changes: usize },
    /// Obligations nothing meets, in the order they were stated.
    Unmet(Vec<Obligation>),
    /// The edges would reverse an order the caller keeps.
    Kept(Keep),
    /// Steps that wait on one another.
    Cycle {
        /// One strongly connected component, ascending: the cycle named.
        members: Vec<usize>,
        /// Every edge between its members.
        edges: Vec<Constraint>,
        /// Every step left unordered, ascending: the cycle's members and
        /// what waits on them.
        waiting: Vec<usize>,
        /// Context from this SCC only: symbolic membership and inline CREATE groups.
        remedy: Option<String>,
    },
}

impl Refusal {
    /// The refusal with its steps named by their subjects in `changes`, the
    /// order the schedule was built over.
    pub fn describe(&self, changes: &ChangeSet) -> String {
        let name = |i: usize| {
            changes.changes.get(i).map_or_else(
                || format!("#{i}"),
                |p| format!("`{}`", pbps_model::escape::Escaped(&p.change.subject())),
            )
        };
        match self {
            Refusal::Outside {
                before,
                after,
                steps,
            } => format!(
                "an ordering edge {before} -> {after} names a step outside the {steps} the plan has"
            ),
            Refusal::Mismatch { steps, changes } => {
                format!("the schedule orders {steps} steps and the plan has {changes}")
            }
            Refusal::Unmet(obligations) => obligations
                .iter()
                .map(|o| o.refusal.clone())
                .collect::<Vec<_>>()
                .join("\n"),
            Refusal::Kept(keep) => keep.refusal.clone(),
            Refusal::Cycle {
                members,
                edges,
                remedy,
                ..
            } => {
                let members: Vec<String> = members.iter().map(|&i| name(i)).collect();
                // An effect edge between a pair another edge already orders
                // the same way adds nothing to why the steps wait, so it is
                // not told twice: a table's own part keeps the text it had
                // before the creation facts were edges.
                let told = |e: &&Constraint| {
                    e.source != Source::Effect
                        || !edges.iter().any(|o| {
                            o.source != Source::Effect && (o.before, o.after) == (e.before, e.after)
                        })
                };
                let edges: Vec<String> = edges
                    .iter()
                    .filter(told)
                    .map(|e| {
                        // A need's number says nothing to a reader.
                        let source = if matches!(e.source, Source::AnyRemover(_)) {
                            "AnyRemover".to_owned()
                        } else {
                            format!("{:?}", e.source)
                        };
                        format!(
                            "{} before {} ({}, {source})",
                            name(e.before),
                            name(e.after),
                            reason_word(e.reason),
                        )
                    })
                    .collect();
                format!(
                    "these steps wait on one another: {}; because {}{}",
                    members.join(", "),
                    edges.join(", "),
                    remedy
                        .as_ref()
                        .map_or_else(String::new, |text| format!("; {text}"))
                )
            }
        }
    }
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.describe(&ChangeSet::default()))
    }
}

fn reason_word(reason: OrderReason) -> &'static str {
    match reason {
        OrderReason::Structural => "structural",
        OrderReason::Binding => "binding",
        OrderReason::Identity => "identity",
        OrderReason::Data => "data",
        OrderReason::Authorization => "authorization",
        OrderReason::Restoration => "restoration",
    }
}

/// A settled plan.
#[derive(Debug, Clone)]
pub struct Settled<S = super::plan::Draft> {
    pub changes: super::PlanningPlan<S>,
    /// The edges that ordered it, over its own positions.
    pub proof: OrderingProof,
    /// For each position of `changes`, the position it came from.
    pub sequence: Vec<usize>,
}

impl<S> Settled<S> {
    /// A settlement is an intermediate result, never an execution permit.
    pub fn into_planning(self) -> super::PlanningPlan<S> {
        self.changes
    }
}

/// Raw settlement remains an implementation detail of order. Its result is
/// never exposed as executable authority.
#[derive(Debug)]
pub(super) struct DraftSettled {
    pub changes: ChangeSet,
    pub proof: OrderingProof,
    pub sequence: Vec<usize>,
}

/// Which of two ready steps goes first (DEC-1956.2).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Tie {
    /// The lowest position first: a step an edge holds back sinks to right
    /// after what it waits for, and nothing else moves. The one in use.
    #[default]
    Sink,
    /// Kahn's algorithm run from the end, the highest position last: what a
    /// step waits for is hoisted to right before it. Kept to show the choice
    /// is a choice: the tests settle both ways where the issue asks for it.
    #[cfg_attr(not(test), allow(dead_code))]
    Hoist,
}

/// The constraints over a plan's steps, and what settles them.
#[derive(Debug, Clone, Default)]
pub struct Schedule {
    steps: usize,
    tie: Tie,
    constraints: BTreeSet<Constraint>,
    /// A graph's lifetime legs, followed only while they cost no refusal.
    hints: BTreeSet<Constraint>,
    keeps: Vec<Keep>,
    obligations: Vec<Obligation>,
    symbolic_constraints: BTreeSet<Constraint>,
    creation_contexts: BTreeMap<usize, String>,
    /// The `depends_on:` lines an annotation edge came from, by the pair it
    /// orders: what a refused cycle names of what the user wrote.
    lines: BTreeMap<(usize, usize), BTreeSet<String>>,
    strict_declared: bool,
}

impl Schedule {
    /// A schedule of `steps` steps and no edge: it settles to their order.
    pub fn new(steps: usize) -> Self {
        Self {
            steps,
            ..Self::default()
        }
    }

    /// Import edges and the symbolic contract's own obligations (DEC-2296.1).
    /// Ordinary graph unmet requirements remain observational `unprovided`
    /// facts: no ordering can meet them (DEC-1954.6, DEC-1956.3).
    pub fn of_graph(graph: &Graph, operations: &[Operation]) -> Self {
        let mut schedule = Self::new(operations.len());
        for e in &graph.edges {
            let reason = reason(e, operations);
            schedule.edge(e.before, e.after, e.source, reason);
            if matches!(e.because, Because::Boundary(_) | Because::Restores(_)) {
                schedule.symbolic_constraints.insert(Constraint {
                    before: e.before,
                    after: e.after,
                    source: e.source,
                    reason,
                });
            }
        }
        for issue in &graph.symbolic_unmet {
            let obligation = symbolic_obligation(issue, operations);
            schedule.obligation(obligation.operation, obligation.refusal);
        }
        // Neither a lifetime leg nor `binding_problem` may refuse here: only
        // the final check judges lifetime facts (DEC-2993.13).
        schedule.hints = graph
            .hints
            .iter()
            .map(|e| Constraint {
                before: e.before,
                after: e.after,
                source: Source::Guess,
                reason: reason(e, operations),
            })
            .collect();
        schedule
    }

    /// `before` runs before `after`.
    pub fn edge(&mut self, before: usize, after: usize, source: Source, reason: OrderReason) {
        self.constraints.insert(Constraint {
            before,
            after,
            source,
            reason,
        });
    }

    /// `before` runs before `after` unless that closes a cycle: a guess, an
    /// edge that rests on a name matched in a text and not on a need the caller
    /// knows (DEC-2389.4). Settling obeys it like any edge, and when steps wait
    /// on one another it drops the guesses between the members of that cycle
    /// and settles again, so the order stated decides there. A cycle that
    /// holds only edges stated with [`Schedule::edge`] is still the refusal.
    pub fn prefer(&mut self, before: usize, after: usize, reason: OrderReason) {
        self.edge(before, after, Source::Guess, reason);
    }

    /// See [`Keep`].
    pub fn keep(&mut self, before: usize, after: usize, refusal: String) {
        self.keeps.push(Keep {
            before,
            after,
            refusal,
        });
    }

    /// See [`Obligation`].
    pub fn obligation(&mut self, operation: usize, refusal: String) {
        self.obligations.push(Obligation { operation, refusal });
    }

    /// The other tie-break, for the tests that hold a property under both.
    #[cfg(test)]
    pub(crate) fn hoisting(mut self) -> Self {
        self.tie = Tie::Hoist;
        self
    }

    /// The orders kept so far, in the order stated.
    pub fn kept_orders(&self) -> &[Keep] {
        &self.keeps
    }

    pub fn constraints(&self) -> &BTreeSet<Constraint> {
        &self.constraints
    }

    pub(crate) fn inline_contexts(
        &mut self,
        changes: &ChangeSet,
        context: &BTreeMap<pbps_model::Uid, String>,
    ) {
        for (at, p) in changes.changes.iter().enumerate() {
            if let pbps_model::Change::Table(pbps_model::TableChange::CreateTable { uid, .. }) =
                &p.change
                && let Some(reason) = context.get(uid)
            {
                self.creation_contexts.insert(at, reason.clone());
            }
        }
    }

    /// The order of the steps, as the positions they came from.
    pub fn sequence(&self) -> Result<Vec<usize>, Refusal> {
        self.settled().map(|(sequence, _)| sequence)
    }

    pub(super) fn final_order(&mut self, lines: BTreeMap<(usize, usize), BTreeSet<String>>) {
        self.lines = lines;
        // A declared cycle already fails the final check. Repair must not
        // set aside a leg that the repaired order still has to satisfy.
        self.strict_declared = true;
    }

    /// `changes`, which the schedule was built over, in its order.
    pub fn settle<S>(&self, plan: super::PlanningPlan<S>) -> Result<Settled<S>, Refusal> {
        let mut schedule = self.clone();
        if let Some(contract) = &plan.annotations {
            schedule.inline_contexts(plan.changes(), &contract.inline);
        }
        let (edges, lines) = plan
            .annotations
            .as_ref()
            .map_or_else(|| Ok(Default::default()), |a| a.settling(&plan))
            .map_err(|refusal| {
                Refusal::Unmet(vec![Obligation {
                    operation: 0,
                    refusal,
                }])
            })?;
        schedule.lines = lines;
        for edge in edges {
            schedule.edge(edge.before, edge.after, edge.source, edge.reason);
        }
        if plan.annotations.as_ref().is_some_and(|a| a.extended) {
            schedule.constraints = schedule
                .constraints
                .into_iter()
                .map(|mut edge| {
                    if edge.source == Source::Inferred {
                        edge.source = Source::Guess;
                    }
                    edge
                })
                .collect();
        }
        schedule.settle_projected(plan)
    }

    pub(super) fn settle_projected<S>(
        &self,
        plan: super::PlanningPlan<S>,
    ) -> Result<Settled<S>, Refusal> {
        let settled = self.settle_raw(plan.payload)?;
        let origins = settled
            .sequence
            .iter()
            .map(|&at| plan.origins[at].clone())
            .collect();
        let identities = plan
            .identities
            .map(|operations| super::reordered_operations(&operations, &settled.sequence));
        let mut changes = super::PlanningPlan::new(
            settled.changes,
            origins,
            plan.logical,
            settled.proof.clone(),
        );
        changes.identities = identities;
        changes.allocator = plan.allocator;
        changes.boundaries = plan.boundaries;
        changes.annotations = plan.annotations;
        changes.captured = plan.captured;
        #[cfg(any(test, debug_assertions))]
        if !self.strict_declared && changes.annotations.is_some() {
            debug_assert!(
                super::verify::annotations(&changes)
                    .expect("checked annotation identities")
                    .is_empty()
            );
        }
        Ok(Settled {
            changes,
            proof: settled.proof,
            sequence: settled.sequence,
        })
    }

    pub(super) fn settle_raw(&self, changes: ChangeSet) -> Result<DraftSettled, Refusal> {
        self.settle_scratch(changes, &mut Vec::new())
    }

    pub(super) fn settle_scratch(
        &self,
        changes: ChangeSet,
        dropped: &mut Vec<super::scratch::DroppedGuess>,
    ) -> Result<DraftSettled, Refusal> {
        if changes.changes.len() != self.steps {
            return Err(Refusal::Mismatch {
                steps: self.steps,
                changes: changes.changes.len(),
            });
        }
        let (sequence, kept) = self.settled_trace(dropped)?;
        let mut position = vec![0usize; self.steps];
        for (at, &from) in sequence.iter().enumerate() {
            position[from] = at;
        }
        let mut taken: Vec<Option<pbps_model::PlannedChange>> =
            changes.changes.into_iter().map(Some).collect();
        let ordered = ChangeSet {
            changes: sequence
                .iter()
                .map(|&i| taken[i].take().expect("a sequence is a permutation"))
                .collect(),
        };
        // A fallback the order followed is still no requirement: sealed, it
        // would become a fence a later stage cannot give up (DEC-2993.13).
        let edges: BTreeSet<OrderEdge> = kept
            .iter()
            .filter(|c| c.source.mandatory())
            .map(|c| OrderEdge {
                before: position[c.before],
                after: position[c.after],
                reason: c.reason,
            })
            .collect();
        // Every kept edge runs forward in the order Kahn's algorithm made and
        // names a step of it, which is all the proof validates.
        let proof = OrderingProof::new(&ordered, edges)
            .expect("a Kahn order runs every edge it kept forward");
        Ok(DraftSettled {
            changes: ordered,
            proof,
            sequence,
        })
    }

    /// The order, and the edges it kept: every edge but those inside a
    /// component made only of `depends_on:` annotations, whose members keep
    /// the order given (DEC-1956.3, #2083).
    fn settled(&self) -> Result<(Vec<usize>, Vec<&Constraint>), Refusal> {
        self.settled_trace(&mut Vec::new())
    }
    /// Settles with the hints, and where that is refused for any reason,
    /// without them: so a refusal is always one the constraints give alone. A
    /// hint that closes a circle is dropped as any guess is, but one can also
    /// push a step past a kept order.
    fn settled_trace(
        &self,
        dropped: &mut Vec<super::scratch::DroppedGuess>,
    ) -> Result<(Vec<usize>, Vec<&Constraint>), Refusal> {
        if !self.hints.is_empty() {
            let mark = dropped.len();
            let hinted = self.constraints.iter().chain(&self.hints).collect();
            if let Ok(settled) = self.settled_over(hinted, dropped) {
                return Ok(settled);
            }
            dropped.truncate(mark);
        }
        self.settled_over(self.constraints.iter().collect(), dropped)
    }

    fn settled_over<'a>(
        &'a self,
        mut kept: Vec<&'a Constraint>,
        dropped: &mut Vec<super::scratch::DroppedGuess>,
    ) -> Result<(Vec<usize>, Vec<&'a Constraint>), Refusal> {
        let n = self.steps;
        if let Some(c) = self
            .constraints
            .iter()
            .find(|c| c.before >= n || c.after >= n || c.before == c.after)
        {
            return Err(Refusal::Outside {
                before: c.before,
                after: c.after,
                steps: n,
            });
        }
        if let Some(k) = self.keeps.iter().find(|k| k.before >= n || k.after >= n) {
            return Err(Refusal::Outside {
                before: k.before,
                after: k.after,
                steps: n,
            });
        }
        if !self.obligations.is_empty() {
            return Err(Refusal::Unmet(self.obligations.clone()));
        }
        let mut emitted = kahn(n, &kept, &[], self.tie);
        // Steps wait on one another: give up the guesses that run against the
        // order given first, and the others only if that is not enough. A
        // by-id fallback goes before any other guess, so that it never costs
        // a lifetime hint; a pin to one of several removers goes next, so
        // that the writers' id order gives way before it (DEC-2993.13).
        let ranks: [fn(Source) -> bool; 3] = [
            |source| source == Source::Fallback,
            |source| matches!(source, Source::AnyRemover(_)),
            |source| source == Source::Guess,
        ];
        for (at, rank) in ranks.into_iter().enumerate() {
            // A need keeps one pin whatever else gives way.
            let held = if at == 1 && emitted.len() < n {
                held_pins(n, &kept, !self.strict_declared)
            } else {
                BTreeSet::new()
            };
            for backward_only in [true, false] {
                if emitted.len() < n
                    && drop_guesses(n, &mut kept, rank, &held, backward_only, dropped)
                {
                    emitted = kahn(n, &kept, &[], self.tie);
                }
            }
        }
        if emitted.len() < n && !self.strict_declared {
            let spans = Spans::of(n, &kept);
            if !spans.inside.is_empty() {
                kept.retain(|c| !spans.inside.contains(&(c.before, c.after)));
                let ordering = spans.ordering(&kept);
                emitted = kahn(n, &ordering.iter().collect::<Vec<_>>(), &[], self.tie);
            }
        }
        // A kept order the edges reversed, among the steps that were placed:
        // the first by where its earlier step landed, then by the order the
        // caller stated them. Checked before a cycle, so a refusal names the
        // first thing that went wrong in the order the plan would run.
        let mut position = vec![usize::MAX; n];
        for (at, &from) in emitted.iter().enumerate() {
            position[from] = at;
        }
        let reversed = self
            .keeps
            .iter()
            .enumerate()
            .filter(|(_, k)| {
                position[k.before] != usize::MAX
                    && position[k.after] != usize::MAX
                    && position[k.after] < position[k.before]
            })
            .min_by_key(|(stated, k)| (position[k.before], *stated));
        if let Some((_, keep)) = reversed {
            return Err(Refusal::Kept(keep.clone()));
        }
        if emitted.len() < n {
            let placed: BTreeSet<usize> = emitted.iter().copied().collect();
            let waiting: Vec<usize> = (0..n).filter(|i| !placed.contains(i)).collect();
            let left: Vec<&Constraint> = kept
                .iter()
                .copied()
                .filter(|c| !placed.contains(&c.before) && !placed.contains(&c.after))
                .collect();
            let members = components(n, &left)
                .into_iter()
                .filter(|members| members.len() > 1)
                .min()
                .unwrap_or_default();
            let inside: BTreeSet<usize> = members.iter().copied().collect();
            let edges: Vec<_> = left
                .iter()
                .filter(|c| inside.contains(&c.before) && inside.contains(&c.after))
                .map(|c| (*c).clone())
                .collect();
            // Only the reported component can justify this remedy. A
            // symbolic edge elsewhere cannot explain an ordinary cycle.
            let mut context = BTreeSet::new();
            if edges
                .iter()
                .any(|edge| self.symbolic_constraints.contains(edge))
            {
                context.insert(super::membership::REMEDY.to_owned());
            }
            // These are engine facts about CREATEs in this exact SCC, not a
            // second cycle test or a new reason to refuse a legal order.
            context.extend(
                members
                    .iter()
                    .filter_map(|at| self.creation_contexts.get(at))
                    .cloned(),
            );
            // The lines the user wrote come last, so the text before them is
            // what it was.
            let mut told: Vec<String> = context.into_iter().collect();
            told.extend(
                edges
                    .iter()
                    .filter(|edge| edge.source == Source::Annotation)
                    .filter_map(|edge| self.lines.get(&(edge.before, edge.after)))
                    .flatten()
                    .map(|line| format!("line you wrote: {line}")),
            );
            let remedy = (!told.is_empty()).then(|| told.join("; "));
            return Err(Refusal::Cycle {
                members,
                edges,
                waiting,
                remedy,
            });
        }
        Ok((emitted, kept))
    }
}

/// The circles made only of `depends_on:` annotations, each ordered as one
/// span. Such a component is planned today, in the order the module sort gave
/// it; the policy is #2083's. Its annotations are set aside, its members are
/// chained in the order given, and every edge that reaches it is redirected:
/// an edge into any member holds its first member, and an edge out of any
/// member leaves from its last. A step ordered against any member is so held
/// outside the span; a step unrelated to every member keeps its place in the
/// order given, which may fall between them, as on master today (#1956
/// review). The chain and the redirected edges order, but the proof holds the
/// edges as stated, which they imply.
#[derive(Default)]
struct Spans {
    /// The edges inside those circles, which the chains stand for.
    inside: BTreeSet<(usize, usize)>,
    chain: Vec<Constraint>,
    /// For each member of such a component: its first and last member.
    ends: BTreeMap<usize, (usize, usize)>,
}

impl Spans {
    fn of(n: usize, kept: &[&Constraint]) -> Self {
        let mut spans = Self::default();
        for members in components(n, kept) {
            if members.len() < 2 {
                continue;
            }
            let inside: BTreeSet<usize> = members.iter().copied().collect();
            let edges: Vec<&Constraint> = kept
                .iter()
                .copied()
                .filter(|c| inside.contains(&c.before) && inside.contains(&c.after))
                .collect();
            if edges.iter().all(|c| c.source == Source::Declared) {
                spans
                    .inside
                    .extend(edges.iter().map(|c| (c.before, c.after)));
                spans
                    .chain
                    .extend(members.windows(2).map(|pair| Constraint {
                        before: pair[0],
                        after: pair[1],
                        source: Source::Declared,
                        reason: OrderReason::Structural,
                    }));
                let span = (members[0], members[members.len() - 1]);
                spans.ends.extend(members.iter().map(|&m| (m, span)));
            }
        }
        spans
    }

    /// The step that stands for `at` where something waits for it to start.
    fn first(&self, at: usize) -> usize {
        self.ends.get(&at).map_or(at, |&(first, _)| first)
    }

    /// The step that stands for `at` where something waits for it to be done.
    fn last(&self, at: usize) -> usize {
        self.ends.get(&at).map_or(at, |&(_, last)| last)
    }

    /// `kept` over the spans: what a Kahn pass orders by.
    fn ordering(&self, kept: &[&Constraint]) -> Vec<Constraint> {
        kept.iter()
            .filter(|c| !self.inside.contains(&(c.before, c.after)))
            .map(|c| Constraint {
                before: self.last(c.before),
                after: self.first(c.after),
                ..(*c).clone()
            })
            .chain(self.chain.iter().cloned())
            .collect()
    }
}

/// The pins [`drop_guesses`] must not take: one for each need every pin of
/// which is in a circle, so that dropping could take them all. A need with a
/// pin outside every component keeps that one anyway (DEC-2993.13).
///
/// A need is met once any one of its removers has run. One Kahn pass decides
/// that exactly, with no search: this is AND/OR precedence, where running a
/// step only ever makes others ready, so no choice has to be undone.
///
/// The pass first obeys the guesses, so that a lifetime leg is not given up
/// where another remover will do. Where a step still never runs, its needs
/// hold every pin, and the circle they stay in is the refusal.
///
/// `contract` says that settlement orders a `depends_on:` circle as a span
/// ([`Spans`]). The pass must then see the same spans, or it can hold a pin
/// that runs first only with the circle opened.
fn held_pins<'a>(n: usize, kept: &[&'a Constraint], contract: bool) -> BTreeSet<&'a Constraint> {
    let mut component = vec![None; n];
    for (id, members) in components(n, kept).into_iter().enumerate() {
        if members.len() > 1 {
            for member in members {
                component[member] = Some(id);
            }
        }
    }
    let mut needs: BTreeMap<(usize, usize), Vec<&'a Constraint>> = BTreeMap::new();
    for &c in kept {
        if let Source::AnyRemover(need) = c.source {
            needs.entry((c.after, need)).or_default().push(c);
        }
    }
    needs.retain(|&(after, _), pins| {
        component[after].is_some() && pins.iter().all(|c| component[c.before] == component[after])
    });
    if needs.is_empty() {
        return BTreeSet::new();
    }
    let spans = |edges: &[&Constraint]| {
        if contract {
            Spans::of(n, edges)
        } else {
            Spans::default()
        }
    };
    // The steps that run, in order, and the spans they ran over.
    let ready = |edges: &[&Constraint]| {
        let spans = spans(edges);
        let any: Vec<(usize, Vec<usize>)> = needs
            .iter()
            .map(|(&(after, _), pins)| {
                let befores = pins.iter().map(|c| spans.last(c.before)).collect();
                (spans.first(after), befores)
            })
            .collect();
        let ordering = spans.ordering(edges);
        let ran = kahn(n, &ordering.iter().collect::<Vec<_>>(), &any, Tie::Sink);
        (ran, spans)
    };
    let mut edges: Vec<&Constraint> = kept
        .iter()
        .copied()
        .filter(|c| !matches!(c.source, Source::AnyRemover(_)))
        .collect();
    let (mut ran, mut over) = ready(&edges);
    if ran.len() < n {
        edges.retain(|c| c.source != Source::Guess);
        // A circle among what is left that is no span is refused further on.
        // It must not hide a remover here.
        let spanned = spans(&edges).inside;
        let mut circle = vec![None; n];
        for (id, members) in components(n, &edges).into_iter().enumerate() {
            if members.len() > 1 {
                for member in members {
                    circle[member] = Some(id);
                }
            }
        }
        edges.retain(|c| {
            circle[c.before].is_none()
                || circle[c.before] != circle[c.after]
                || spanned.contains(&(c.before, c.after))
        });
        (ran, over) = ready(&edges);
    }
    let mut position = vec![usize::MAX; n];
    for (at, &step) in ran.iter().enumerate() {
        position[step] = at;
    }
    let mut held = BTreeSet::new();
    for ((after, _), pins) in needs {
        let starts = position[over.first(after)];
        if starts == usize::MAX {
            held.extend(pins);
        } else {
            // The first in the order given among those that ran before it.
            held.extend(
                pins.into_iter()
                    .find(|c| position[over.last(c.before)] < starts),
            );
        }
    }
    held
}

/// Drops from `kept` the guesses of one `rank` between two members of one
/// strongly connected component, but for those `held`, and says whether any
/// was: those that run
/// against the order given (`after` earlier than `before`) when
/// `backward_only`, else all of them. The order given is one the ordinary route
/// proved valid, and each cycle has an edge against it, so the first step is
/// the least that can break a cycle that holds a guess against it and keeps the
/// guesses that run with it. Each cycle lies inside one component, so after the
/// second step of every rank what is left of them holds no guess (DEC-2389.4).
/// A guess between components, and one in no cycle, is kept.
fn drop_guesses(
    n: usize,
    kept: &mut Vec<&Constraint>,
    rank: fn(Source) -> bool,
    held: &BTreeSet<&Constraint>,
    backward_only: bool,
    dropped: &mut Vec<super::scratch::DroppedGuess>,
) -> bool {
    let mut component = vec![usize::MAX; n];
    let groups = components(n, kept);
    for (id, members) in groups.iter().enumerate() {
        if members.len() > 1 {
            for member in members {
                component[*member] = id;
            }
        }
    }
    let before = kept.len();
    kept.retain(|c| {
        let keep = !rank(c.source)
            || held.contains(c)
            || component[c.before] == usize::MAX
            || component[c.before] != component[c.after]
            || (backward_only && c.after > c.before);
        if !keep {
            dropped.push(super::scratch::DroppedGuess {
                edge: (*c).clone(),
                members: groups[component[c.before]].clone(),
                backward_only,
            });
        }
        keep
    });
    kept.len() != before
}

/// Kahn's algorithm, the lowest position first among the steps that are
/// ready: a step waits where an edge holds it and otherwise keeps the order
/// given (DEC-1956.2). Returns the steps it could place, in order; fewer than
/// `n` when the rest wait on one another.
///
/// Each `(after, befores)` of `any` also holds `after` until one of `befores`
/// is placed ([`held_pins`]).
fn kahn(
    n: usize,
    constraints: &[&Constraint],
    any: &[(usize, Vec<usize>)],
    tie: Tie,
) -> Vec<usize> {
    let mut incoming = vec![0usize; n];
    let mut outgoing: Vec<BTreeSet<usize>> = vec![BTreeSet::new(); n];
    for c in constraints {
        let (from, to) = match tie {
            Tie::Sink => (c.before, c.after),
            Tie::Hoist => (c.after, c.before),
        };
        if outgoing[from].insert(to) {
            incoming[to] += 1;
        }
    }
    let mut waiting = vec![Vec::new(); n];
    let mut met = vec![false; any.len()];
    for (at, (after, befores)) in any.iter().enumerate() {
        incoming[*after] += 1;
        for &before in befores {
            waiting[before].push(at);
        }
    }
    let mut ready: BTreeSet<usize> = (0..n).filter(|&i| incoming[i] == 0).collect();
    let mut out = Vec::with_capacity(n);
    loop {
        let next = match tie {
            Tie::Sink => ready.pop_first(),
            Tie::Hoist => ready.pop_last(),
        };
        let Some(i) = next else { break };
        out.push(i);
        let first = waiting[i]
            .iter()
            .filter(|&&at| !std::mem::replace(&mut met[at], true))
            .map(|&at| &any[at].0);
        for &after in outgoing[i].iter().chain(first) {
            incoming[after] -= 1;
            if incoming[after] == 0 {
                ready.insert(after);
            }
        }
    }
    if tie == Tie::Hoist {
        out.reverse();
    }
    out
}

/// The strongly connected components of the edges, each ascending, in
/// ascending order of their least member (Tarjan's algorithm, iterative, so a
/// long chain cannot overflow the stack).
fn components(n: usize, constraints: &[&Constraint]) -> Vec<Vec<usize>> {
    let mut outgoing: Vec<Vec<usize>> = vec![Vec::new(); n];
    for c in constraints {
        outgoing[c.before].push(c.after);
    }
    for next in &mut outgoing {
        next.sort_unstable();
        next.dedup();
    }
    let mut index = vec![usize::MAX; n];
    let mut low = vec![0usize; n];
    let mut on_stack = vec![false; n];
    let mut stack: Vec<usize> = Vec::new();
    let mut found: Vec<Vec<usize>> = Vec::new();
    let mut counter = 0;
    for root in 0..n {
        if index[root] != usize::MAX {
            continue;
        }
        // (vertex, next child to visit)
        let mut work: Vec<(usize, usize)> = vec![(root, 0)];
        index[root] = counter;
        low[root] = counter;
        counter += 1;
        stack.push(root);
        on_stack[root] = true;
        while let Some(&mut (v, ref mut child)) = work.last_mut() {
            if let Some(&w) = outgoing[v].get(*child) {
                *child += 1;
                if index[w] == usize::MAX {
                    index[w] = counter;
                    low[w] = counter;
                    counter += 1;
                    stack.push(w);
                    on_stack[w] = true;
                    work.push((w, 0));
                } else if on_stack[w] {
                    low[v] = low[v].min(index[w]);
                }
                continue;
            }
            work.pop();
            if let Some(&(parent, _)) = work.last() {
                low[parent] = low[parent].min(low[v]);
            }
            if low[v] == index[v] {
                let mut members = Vec::new();
                while let Some(w) = stack.pop() {
                    on_stack[w] = false;
                    members.push(w);
                    if w == v {
                        break;
                    }
                }
                members.sort_unstable();
                found.push(members);
            }
        }
    }
    found.sort();
    found
}

/// The sealed reason of an effect edge (DEC-1956.1): an exhaustive match, so
/// an edge with no reason does not compile. The effect behind the edge
/// decides, not its source; a source decides only where it is the whole
/// story (evidence, an annotation, a search's proposal).
pub fn reason(edge: &Edge, operations: &[Operation]) -> OrderReason {
    match edge.source {
        Source::Binding => OrderReason::Binding,
        Source::Execution => OrderReason::Authorization,
        Source::Declared | Source::Annotation => OrderReason::Structural,
        // A proposed edge orders a slot's handover (#1957).
        Source::Search => OrderReason::Identity,
        Source::Inferred | Source::Fallback | Source::AnyRemover(_) => reason(
            &Edge {
                source: Source::Lexical,
                ..edge.clone()
            },
            operations,
        ),
        Source::Effect | Source::Lexical | Source::Catalog | Source::Guess => match &edge.because {
            Because::VersionSpan(_)
            | Because::NeedsVersion(_)
            | Because::ReadsVersion(_)
            | Because::InstallsBinding(_)
            | Because::BindingBeforeRelease(_)
            | Because::ReleasesConsumerBinding(_)
            | Because::ReleasesBinding(_)
            | Because::ReleasesBeforeReinstall(_) => OrderReason::Binding,
            Because::Boundary(_) => OrderReason::Structural,
            Because::Restores(_) => OrderReason::Restoration,
            Because::Creates(key)
            | Because::Removes(key)
            | Because::Frees(key)
            | Because::Precedes(key)
            | Because::BeforeRewrite(key) => of_key(key),
            // A rename moves the address its reader spells.
            Because::Rewrites(key) => {
                let renames = |i: usize| {
                    operations.get(i).is_some_and(|op| {
                        matches!(
                            op.change(),
                            pbps_model::Change::Table(pbps_model::TableChange::RenameTable { .. })
                                | pbps_model::Change::Column(
                                    pbps_model::ColumnChange::RenameColumn { .. }
                                )
                                | pbps_model::Change::Role(
                                    pbps_model::RoleChange::RenameRole { .. }
                                )
                        )
                    })
                };
                if renames(edge.before) || renames(edge.after) {
                    OrderReason::Identity
                } else {
                    of_key(key)
                }
            }
            Because::RowSecurity => OrderReason::Structural,
            Because::Writes(_) => OrderReason::Data,
            // Two writes of one object are a question of which instance
            // stands; two writes of values or rows, of which values do.
            Because::WriteWrite(Resource::Object(
                ObjectKey::Row { .. } | ObjectKey::Rows { .. },
                _,
            ))
            | Because::WriteWrite(Resource::Column(_)) => OrderReason::Data,
            Because::WriteWrite(Resource::Object(
                ObjectKey::Type(_)
                | ObjectKey::Search(_)
                | ObjectKey::Table(_)
                | ObjectKey::Column(_)
                | ObjectKey::Role(_)
                | ObjectKey::Extension(_)
                | ObjectKey::Default(_)
                | ObjectKey::Module(_)
                | ObjectKey::NotNull(_)
                | ObjectKey::Part { .. }
                | ObjectKey::Grant { .. },
                _,
            )) => OrderReason::Identity,
            // The order of a table's columns is its shape.
            Because::WriteWrite(Resource::Object(ObjectKey::ColumnOrder(_), _)) => {
                OrderReason::Structural
            }
            // One address passes from the baseline's instance to the plan's.
            Because::Replaces(_) => OrderReason::Identity,
            Because::Declared => OrderReason::Structural,
        },
    }
}

/// What depending on an object is, by the kind of object.
fn of_key(key: &ObjectKey) -> OrderReason {
    match key {
        ObjectKey::Row { .. } | ObjectKey::Rows { .. } => OrderReason::Data,
        ObjectKey::Grant { .. } | ObjectKey::Role(_) => OrderReason::Authorization,
        ObjectKey::Type(_)
        | ObjectKey::Search(_)
        | ObjectKey::Extension(_)
        | ObjectKey::Table(_)
        | ObjectKey::Column(_)
        | ObjectKey::Default(_)
        | ObjectKey::Module(_)
        | ObjectKey::NotNull(_)
        | ObjectKey::ColumnOrder(_)
        | ObjectKey::Part { .. } => OrderReason::Structural,
    }
}

/// The settle check the verifier runs (DEC-1956.3): the effect graph, settled
/// over the order given, must give it back. Where it would not, each edge the
/// order runs the other way is named, as the verifier named them before
/// `settle` existed; annotations are the replay's (`BrokenDeclared`).
pub(crate) fn unsettled(graph: &Graph, operations: &[Operation]) -> Vec<Edge> {
    let schedule = Schedule::of_graph(graph, operations);
    let identity = |sequence: &[usize]| sequence.iter().enumerate().all(|(at, &i)| at == i);
    match schedule.sequence() {
        Ok(sequence) if identity(&sequence) => Vec::new(),
        Ok(_) | Err(_) => graph
            .edges
            .iter()
            // A soft edge requires nothing; the replay judges what it gave
            // way to.
            .filter(|e| e.source.mandatory() && e.source != Source::Declared && e.before >= e.after)
            .cloned()
            .collect(),
    }
}

/// Which steps a settled order moved: a step any later one now precedes.
/// What a pass that used to move steps one by one reports as its count.
pub fn moved(sequence: &[usize]) -> usize {
    let mut furthest: Option<usize> = None;
    let mut count = 0;
    for &i in sequence {
        if furthest.is_some_and(|f| f > i) {
            count += 1;
        }
        furthest = Some(furthest.map_or(i, |f| f.max(i)));
    }
    count
}
