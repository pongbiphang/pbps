//! Install and release legs for exact definition and shape versions.

use std::collections::{BTreeMap, BTreeSet};

use pbps_dialect::Dialect;
use pbps_model::operation::{
    Binding, BindingRead, BindingReadError, ColumnKey, Effects, Facet, Incarnation, Lifetime,
    ObjectKey, OpeningBindingRead, OpeningBindings, Operation, Owners, PartKey, Requirement,
    Resource, Snapshot, Version,
};

use super::{Baseline, Because, Edge, Source};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LifetimeProblem {
    pub(super) at: usize,
    pub(super) kind: Box<Problem>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Problem {
    Missing(Version),
    AlreadyLive(Version),
    OpeningStart(Version),
    Duplicate(usize, &'static str, Version),
    Read(Version, BindingReadError),
    Unqueried(Version),
    Held(Binding),
    AlreadyBound(Binding),
    Unbound(Binding),
}

impl Problem {
    fn at(self, at: usize) -> LifetimeProblem {
        LifetimeProblem {
            at,
            kind: Box::new(self),
        }
    }
}

impl LifetimeProblem {
    pub(super) fn describe(&self, name: impl Fn(usize) -> String) -> String {
        let step = name(self.at);
        let action = match self.kind.as_ref() {
            Problem::Missing(v) => format!("needs {} to be live", version(v)),
            Problem::AlreadyLive(v) => format!("starts {} again", version(v)),
            Problem::OpeningStart(v) => {
                format!(
                    "starts {}, which only the opening snapshot holds",
                    version(v)
                )
            }
            Problem::Duplicate(first, boundary, v) => {
                format!("and {} both {boundary} {}", name(*first), version(v))
            }
            Problem::Read(v, cause) => format!("cannot read bindings of {}: {cause}", version(v)),
            Problem::Unqueried(v) => format!("needs an opening binding read for {}", version(v)),
            Problem::Held(b) => format!("cannot retire the input still bound from {}", binding(b)),
            Problem::AlreadyBound(b) => format!("reinstalls the live binding from {}", binding(b)),
            Problem::Unbound(b) => format!("cannot release the absent binding from {}", binding(b)),
        };
        format!("{step} {action}")
    }
}

pub(super) fn binding(b: &Binding) -> String {
    format!("{} to {}", version(&b.consumer), version(&b.input))
}

pub(super) fn step(operations: &[Operation], at: usize) -> String {
    let op = &operations[at];
    let subject = pbps_model::Text::from(op.change().subject());
    format!("step {} ({})", op.id(), subject.shown())
}

pub(super) fn version(v: &Version) -> String {
    let column = |key: &ColumnKey| match key {
        ColumnKey::Recorded(column) => format!("column {}", column.uid()),
        ColumnKey::Partition { table, column } => {
            format!("column {} of partition {}", column.shown(), table.uid())
        }
    };
    let object = if let ObjectKey::Column(key) = &v.object {
        column(key)
    } else if let ObjectKey::Default(key) = &v.object {
        format!("the expression of {}", column(key))
    } else if let ObjectKey::Part { table, part } = &v.object {
        let name = if let PartKey::Check(name) = part {
            format!("check {}", name.shown())
        } else if let PartKey::Index(name) = part {
            format!("index {}", name.shown())
        } else if let PartKey::Computed(name) = part {
            format!("computed column {}", name.shown())
        } else {
            format!("{part:?}")
        };
        format!("{name} of table {}", table.uid())
    } else {
        format!("{:?}", v.object)
    };
    let phase = match v.incarnation {
        Incarnation::Base => "opening",
        Incarnation::Final => "new",
    };
    let facet = match v.facet {
        Facet::Definition => "definition",
        Facet::Shape => "shape",
    };
    format!("the {phase} {facet} of {object}")
}

fn opening_presence(baseline: &Baseline, v: &Version) -> Option<bool> {
    if v.incarnation != Incarnation::Base {
        return Some(false);
    }
    match baseline.opening.as_ref().and_then(|reads| reads.get(v)) {
        Some(Ok(BindingRead::Observed(_))) => Some(true),
        Some(Ok(BindingRead::Absent)) => Some(false),
        Some(Ok(BindingRead::Unqueried) | Err(_)) | None => baseline.holds(&v.object),
    }
}

/// Whether the opening snapshot could hold this binding. A version the plan
/// makes is bound to nothing there.
fn may_open(b: &Binding) -> bool {
    [&b.consumer, &b.input]
        .iter()
        .all(|v| v.incarnation == Incarnation::Base)
}

/// The opening bindings one finishing run is judged by. They are read at most
/// once, so a repair and the check after it speak of the same facts.
#[derive(Default)]
pub(super) struct OpeningEvidence<'a> {
    supplied: Option<&'a OpeningBindings>,
    read: Option<OpeningBindings>,
}

impl<'a> OpeningEvidence<'a> {
    /// `supplied` is what a connected caller has already read.
    pub(super) fn new(supplied: Option<&'a OpeningBindings>) -> Self {
        Self {
            supplied,
            read: None,
        }
    }

    /// `None` for a plan with no lifetime facts: it has nothing to judge, and
    /// the hook is not called. A failed read ends the run with its error.
    pub(super) fn read(
        &mut self,
        dialect: &(impl Dialect + ?Sized),
        operations: &[Operation],
        effects: &[Effects],
        before: Snapshot<'_>,
        after: Snapshot<'_>,
        owners: &dyn Owners,
    ) -> Result<Option<OpeningBindings>, BindingReadError> {
        if effects.iter().all(|fx| fx.lifetimes.is_empty()) {
            return Ok(None);
        }
        if self.read.is_none() {
            self.read =
                Some(dialect.opening_bindings(operations, before, after, owners, self.supplied)?);
        }
        Ok(self.read.clone())
    }
}

fn unread_opening(
    baseline: &Baseline,
    reads: &OpeningBindings,
    effects: &[Effects],
) -> Option<LifetimeProblem> {
    let unread = |read: &OpeningBindingRead| matches!(read, Err(_) | Ok(BindingRead::Unqueried));
    // Only an opening version stands at the opening snapshot to hold anything
    // there.
    let mut hidden = reads
        .iter()
        .filter(|(subject, read)| subject.incarnation == Incarnation::Base && unread(read))
        .peekable();
    // The first unread consumer of all, the first with no scope, and the
    // first on each table a scope names.
    let any = *hidden.peek()?;
    let mut unscoped = None;
    let mut by_table = BTreeMap::new();
    for (subject, read) in hidden {
        // Only the producer knows where a consumer's inputs lie. Its own table
        // does not bound them.
        if let Err(BindingReadError::Incomplete {
            within: Some(tables),
            ..
        }) = read
        {
            for table in tables {
                by_table.entry(table.uid()).or_insert((subject, read));
            }
        } else {
            unscoped.get_or_insert((subject, read));
        }
    }
    let failed = |subject: &Version| {
        reads
            .get_key_value(subject)
            .filter(|(_, read)| unread(read))
    };
    // A read that contradicts the baseline establishes nothing about its
    // subject, so no fact may rest on it: not even a point read.
    let conflicting = |subject: &Version| {
        failed(subject).filter(|(subject, read)| {
            subject.incarnation == Incarnation::Base
                && matches!(read, Err(BindingReadError::Conflicting { .. }))
        })
    };
    for (at, fx) in effects.iter().enumerate() {
        let Some((subject, read)) = fx.lifetimes.iter().find_map(|fact| match fact {
            // Only an opening version can be an unread consumer's input. A
            // scope names tables, so it says nothing about a version that lies
            // on none (a module, say): every unread read blocks that one.
            Lifetime::Ends(v) if v.incarnation == Incarnation::Base => failed(v)
                .or_else(|| match baseline.version_table(v) {
                    Some(table) => by_table.get(table).copied(),
                    None => Some(any),
                })
                .or(unscoped),
            Lifetime::Needs(v) => conflicting(v),
            // The consumer's read says whether this binding already stands:
            // without it a bind is not new and an unbind is not justified.
            Lifetime::Binds(b) | Lifetime::Unbinds(b) => may_open(b)
                .then(|| failed(&b.consumer))
                .flatten()
                .or_else(|| conflicting(&b.consumer))
                .or_else(|| conflicting(&b.input)),
            Lifetime::Starts(_) | Lifetime::Ends(_) => None,
        }) else {
            continue;
        };
        let problem = match read {
            Err(cause) => Problem::Read(subject.clone(), cause.clone()),
            Ok(_) => Problem::Unqueried(subject.clone()),
        };
        return Some(problem.at(at));
    }
    None
}

fn opening<'a>(
    baseline: &Baseline,
    reads: &'a OpeningBindings,
    effects: &[Effects],
    first: usize,
) -> Result<impl Iterator<Item = &'a Binding> + use<'a>, LifetimeProblem> {
    if let Some(problem) = unread_opening(baseline, reads, effects) {
        return Err(problem);
    }
    let observed = reads.iter().filter_map(|(subject, read)| {
        if let Ok(BindingRead::Observed(bindings)) = read {
            Some((subject, bindings))
        } else {
            None
        }
    });
    // A complete observation stands even where the baseline cannot establish
    // an input it names: the uncertainty is only whether that input exists.
    // The replay treats such an input as not there, so a step that retires or
    // needs it refuses, and no other step depends on it.
    for (subject, bindings) in observed.clone() {
        if subject.incarnation != Incarnation::Base
            || bindings.iter().any(|b| {
                &b.consumer != subject || opening_presence(baseline, &b.input) == Some(false)
            })
        {
            let cause = BindingReadError::Conflicting {
                subject: Box::new(subject.object.clone()),
            };
            return Err(Problem::Read(subject.clone(), cause).at(first));
        }
    }
    Ok(observed.flat_map(|(_, bindings)| bindings))
}

#[derive(Clone, Copy, Default)]
struct Extent {
    /// Whether it stands at the opening snapshot. `None` is a pass with no
    /// evidence asking about what that snapshot may hold. It is not "no".
    opening: Option<bool>,
    start: Option<usize>,
    end: Option<usize>,
}

impl Extent {
    /// `None` when the opening answer is: no check refuses on an unknown.
    fn live(self, at: usize, after: bool) -> Option<bool> {
        let opening = self.opening?;
        let passed = |boundary: usize| boundary < at || (after && boundary == at);
        let started = self.start.is_some_and(passed);
        let ended = self.end.is_some_and(passed);
        // Released and then installed again: it holds until the release and
        // from the install, and not between them.
        let twice = opening && self.start.zip(self.end).is_some_and(|(s, e)| e < s);
        Some(if twice {
            started || !ended
        } else {
            (opening || started) && !ended
        })
    }
}

/// Positions of the stated facts. Ordering and replay consume these
/// independently, so the sequence the graph accepts still needs checking.
///
/// Only the final replay judges. It has read the opening bindings: it answers
/// every opening question from them and fails closed. Every earlier pass has
/// not, and only takes the legs as hints.
pub(super) struct FactIndex<'a> {
    baseline: &'a Baseline,
    versions: BTreeMap<&'a Version, Extent>,
    bindings: BTreeMap<&'a Binding, Extent>,
    reads: Vec<(usize, &'a Version)>,
    /// The first fact no order can satisfy: a duplicate boundary, or a start
    /// of an opening version.
    invalid: Option<LifetimeProblem>,
}

impl<'a> FactIndex<'a> {
    pub(super) fn of(
        effects: &'a [Effects],
        baseline: &'a Baseline,
    ) -> Result<Option<Self>, LifetimeProblem> {
        let Some(first) = effects.iter().position(|fx| !fx.lifetimes.is_empty()) else {
            return Ok(None);
        };
        let mut facts = Self {
            baseline,
            versions: BTreeMap::new(),
            bindings: BTreeMap::new(),
            reads: Vec::new(),
            invalid: None,
        };
        if let Some(reads) = &baseline.opening {
            for binding in opening(baseline, reads, effects, first)? {
                facts.bindings.entry(binding).or_default().opening = Some(true);
            }
        }
        for (at, fx) in effects.iter().enumerate().skip(first) {
            for fact in &fx.lifetimes {
                let (slot, version, boundary) = match fact {
                    // An opening version is the baseline's own; no step makes it.
                    Lifetime::Starts(v) if v.incarnation == Incarnation::Base => {
                        if facts.invalid.is_none() {
                            facts.invalid = Some(Problem::OpeningStart(v.clone()).at(at));
                        }
                        continue;
                    }
                    Lifetime::Starts(v) => {
                        (&mut facts.versions.entry(v).or_default().start, v, "start")
                    }
                    Lifetime::Ends(v) => (&mut facts.versions.entry(v).or_default().end, v, "end"),
                    Lifetime::Binds(b) => (
                        &mut facts.bindings.entry(b).or_default().start,
                        &b.consumer,
                        "bind",
                    ),
                    Lifetime::Unbinds(b) => (
                        &mut facts.bindings.entry(b).or_default().end,
                        &b.consumer,
                        "unbind",
                    ),
                    Lifetime::Needs(v) => {
                        facts.reads.push((at, v));
                        continue;
                    }
                };
                let first = *slot.get_or_insert(at);
                if first != at && facts.invalid.is_none() {
                    facts.invalid =
                        Some(Problem::Duplicate(first, boundary, version.clone()).at(at));
                }
            }
        }
        // A binding no read listed does not stand. With no read at all, one
        // the opening snapshot could hold stays unknown.
        for (b, extent) in &mut facts.bindings {
            if extent.opening.is_none() && (baseline.opening.is_some() || !may_open(b)) {
                extent.opening = Some(false);
            }
        }
        Ok(Some(facts))
    }

    fn version(&self, v: &Version) -> Extent {
        // A new version is never at the opening snapshot. For an opening one
        // only the evidence answers, and what it cannot place is not there.
        let answered = v.incarnation != Incarnation::Base || self.baseline.opening.is_some();
        Extent {
            opening: answered.then(|| opening_presence(self.baseline, v) == Some(true)),
            ..self.versions.get(v).copied().unwrap_or_default()
        }
    }

    fn producer(
        &self,
        v: &Version,
        at: usize,
        after: bool,
    ) -> Result<Option<usize>, LifetimeProblem> {
        let extent = self.version(v);
        let start = extent.start.filter(|&start| start != at || after);
        if start.is_none() && extent.opening == Some(false) {
            return Err(Problem::Missing(v.clone()).at(at));
        }
        Ok(start)
    }

    pub(super) fn legs(&self) -> Result<BTreeSet<Edge>, LifetimeProblem> {
        if let Some(problem) = &self.invalid {
            return Err(problem.clone());
        }
        let mut edges = BTreeSet::new();
        let mut leg = |before, after, because| {
            if let (Some(before), Some(after)) = (before, after)
                && before != after
            {
                edges.insert(Edge {
                    before,
                    after,
                    source: Source::Binding,
                    because,
                });
            }
        };
        for (&v, extent) in &self.versions {
            if let Some(end) = extent.end {
                leg(
                    self.producer(v, end, false)?,
                    Some(end),
                    Because::VersionSpan(v.clone()),
                );
            }
        }
        for &(at, v) in &self.reads {
            leg(
                self.producer(v, at, false)?,
                Some(at),
                Because::NeedsVersion(v.clone()),
            );
            leg(
                Some(at),
                self.version(v).end,
                Because::ReadsVersion(v.clone()),
            );
        }
        for (&b, span) in &self.bindings {
            let consumer_end = self.version(&b.consumer).end;
            // An install and a release at two steps. The opening snapshot says
            // which is first: a standing binding is released and installed
            // again, a new one is installed and then released, and a pass that
            // read nothing orders neither.
            let both = span.start.zip(span.end).filter(|(s, e)| s != e);
            // The release that has to follow the install, and the one the end
            // of the input has to follow.
            let (closed_by, retired_by) = match (both, span.opening) {
                // Installed again, only the consumer's end releases it.
                (Some(_), Some(true)) => (consumer_end, consumer_end),
                // Either release may turn out to be the last one.
                (Some(_), None) => (consumer_end, span.end),
                _ => {
                    let release = span.end.or(consumer_end);
                    (release, release)
                }
            };
            if let Some(at) = span.start {
                if span.opening == Some(true) && both.is_none() {
                    return Err(Problem::AlreadyBound(b.clone()).at(at));
                }
                if closed_by == Some(at) {
                    return Err(Problem::Unbound(b.clone()).at(at));
                }
                for v in [&b.consumer, &b.input] {
                    leg(
                        self.producer(v, at, true)?,
                        Some(at),
                        Because::InstallsBinding(b.clone()),
                    );
                }
                leg(
                    Some(at),
                    closed_by,
                    Because::BindingBeforeRelease(b.clone()),
                );
            }
            if let Some((install, release)) = both
                && span.opening == Some(true)
            {
                leg(
                    Some(release),
                    Some(install),
                    Because::ReleasesBeforeReinstall(b.clone()),
                );
            }
            if let Some(at) = span.end
                && span.start.is_none()
                && span.opening == Some(false)
            {
                return Err(Problem::Unbound(b.clone()).at(at));
            }
            leg(
                span.end,
                consumer_end,
                Because::ReleasesConsumerBinding(b.clone()),
            );
            if let Some(end) = self.version(&b.input).end {
                let release = retired_by.ok_or_else(|| Problem::Held(b.clone()).at(end))?;
                leg(
                    Some(release),
                    Some(end),
                    Because::ReleasesBinding(b.clone()),
                );
                // With neither transition ordered, the release no longer
                // carries the install ahead of the input's end.
                if both.is_some() && span.opening.is_none() {
                    leg(
                        span.start,
                        Some(end),
                        Because::ReadsVersion(b.input.clone()),
                    );
                }
            }
        }
        Ok(edges)
    }

    pub(super) fn replay(&self) -> Result<(), LifetimeProblem> {
        // Compare the interval at each read or boundary in the supplied order.
        // Consumer ends release their bindings within the same atomic step.
        let mut first = None;
        let mut fail = |at, problem: Problem| {
            if first.as_ref().is_none_or(|p: &LifetimeProblem| at < p.at) {
                first = Some(problem.at(at));
            }
        };
        if let Some(problem) = &self.invalid {
            if let Problem::Duplicate(_, "start", v) = problem.kind.as_ref() {
                fail(problem.at, Problem::AlreadyLive(v.clone()));
            } else {
                fail(problem.at, (*problem.kind).clone());
            }
        }
        for &(at, v) in &self.reads {
            if self.version(v).live(at, false) == Some(false) {
                fail(at, Problem::Missing(v.clone()));
            }
        }
        for &v in self.versions.keys() {
            let span = self.version(v);
            if let Some(at) = span.end
                && span.live(at, false) == Some(false)
            {
                fail(at, Problem::Missing(v.clone()));
            }
        }
        for (&b, &span) in &self.bindings {
            let consumer = self.version(&b.consumer);
            let input = self.version(&b.input);
            if let Some(at) = span.end
                && (span.live(at, false) == Some(false) || consumer.live(at, false) == Some(false))
            {
                fail(at, Problem::Unbound(b.clone()));
            }
            if let Some(at) = span.start {
                for (v, interval) in [(&b.consumer, consumer), (&b.input, input)] {
                    if interval.live(at, true) == Some(false) {
                        fail(at, Problem::Missing(v.clone()));
                    }
                }
                if span.live(at, false) == Some(true) {
                    fail(at, Problem::AlreadyBound(b.clone()));
                }
            }
            if let Some(at) = input.end
                && span.live(at, true) == Some(true)
                && consumer.end.is_none_or(|end| at < end)
                && span.start != Some(at)
            {
                fail(at, Problem::Held(b.clone()));
            }
        }
        first.map_or(Ok(()), Err)
    }
}

/// What the final repair may give up when lifetime legs refuse an order: the
/// by-id order between two writers of one object a lifetime fact names, which
/// remover of such an object a step waits for (DEC-3250.1), and which of its
/// writers a reader the graph leaves unordered falls between (DEC-3316.1).
/// Nothing else is listed here, so nothing else can be relaxed.
#[derive(Debug, Default)]
pub(super) struct Relaxable {
    /// The writers of one instance, in the order of their ids.
    pub(super) chains: BTreeMap<Resource, Vec<usize>>,
    /// One for each requirement another remover could answer.
    pub(super) pins: Vec<Pin>,
    /// One for each `Exists` the builder leaves unordered.
    pub(super) readers: Vec<Reader>,
}

/// An `Exists` on an object that both a step creates and a step removes. The
/// builder cannot tell which instance it reads, so it gives no edge, and the
/// scheduler's tie-break decides alone (#3316). A candidate may choose the
/// creator it follows and the remover it precedes.
#[derive(Debug)]
pub(super) struct Reader {
    pub(super) step: usize,
    /// The requirement's place in the step's `requires`.
    pub(super) number: usize,
    /// The other steps that create the object, in the order of their ids.
    pub(super) creators: Vec<usize>,
    /// The other steps that remove it, in the order of their ids.
    pub(super) removers: Vec<usize>,
    pub(super) key: ObjectKey,
    /// Whether the reader is itself the lowest-id remover. While the
    /// object's removers keep their ids the builder then sees no other
    /// remover and orders the reader without a choice.
    pub(super) removes_first: bool,
}

/// The remover one requirement waits for.
#[derive(Debug)]
pub(super) struct Pin {
    pub(super) step: usize,
    /// The requirement's place in the step's `requires`.
    pub(super) number: usize,
    pub(super) key: ObjectKey,
    /// The remover the graph builder gives it while its object's removers
    /// keep their ids: the lowest id that passes the target filter.
    pub(super) original: usize,
    /// The remover that answers it once they may run in another order, until
    /// the search chooses another: the lowest id among those that can.
    pub(super) lowest: usize,
    /// The removers that can answer the requirement as `lowest` does, in the
    /// order of their ids.
    pub(super) eligible: Vec<usize>,
    /// For a release gap, the other steps that create the object again, in
    /// the order of their ids. The builder makes the gap precede them all; a
    /// candidate may name the one that ends it, since one that runs before the
    /// remover cannot (#3316). Empty for every other requirement.
    pub(super) successors: Vec<usize>,
}

/// The objects any version of any fact is about, both ends of a binding.
fn named(effects: &[Effects]) -> BTreeSet<&ObjectKey> {
    effects
        .iter()
        .flat_map(|fx| &fx.lifetimes)
        .flat_map(|fact| match fact {
            Lifetime::Starts(v) | Lifetime::Ends(v) | Lifetime::Needs(v) => [Some(v), None],
            Lifetime::Binds(b) | Lifetime::Unbinds(b) => [Some(&b.consumer), Some(&b.input)],
        })
        .flatten()
        .map(|v| &v.object)
        .collect()
}

/// `edges` are the graph of `effects` over `operations`.
pub(super) fn relaxable(
    operations: &[Operation],
    effects: &[Effects],
    edges: &BTreeSet<Edge>,
) -> Relaxable {
    let named = named(effects);
    // Which row stands, what it holds and the order of a table's columns are
    // results of the order, which no lifetime fact describes.
    let relaxes = |key: &ObjectKey| {
        named.contains(key)
            && !matches!(
                key,
                ObjectKey::Row { .. } | ObjectKey::Rows { .. } | ObjectKey::ColumnOrder(_)
            )
    };
    let by_id = |mut steps: Vec<usize>| {
        steps.sort_by_key(|&at| operations[at].id());
        steps.dedup();
        steps
    };
    let mut chains: BTreeMap<Resource, Vec<usize>> = BTreeMap::new();
    for edge in edges {
        if let Because::WriteWrite(resource @ Resource::Object(key, _)) = &edge.because
            && relaxes(key)
        {
            chains
                .entry(resource.clone())
                .or_default()
                .extend([edge.before, edge.after]);
        }
    }
    let mut removers: BTreeMap<ObjectKey, Vec<usize>> = BTreeMap::new();
    let mut creators: BTreeMap<&ObjectKey, Vec<usize>> = BTreeMap::new();
    for (at, fx) in effects.iter().enumerate() {
        for resource in &fx.removes {
            if let Resource::Object(key, _) = resource
                && relaxes(key)
            {
                removers.entry(key.clone()).or_default().push(at);
            }
        }
        for resource in &fx.creates {
            if let Resource::Object(key, _) = resource {
                creators.entry(key).or_default().push(at);
            }
        }
    }
    let removers: BTreeMap<_, _> = removers
        .into_iter()
        .map(|(key, steps)| (key, by_id(steps)))
        .collect();
    let ends = |at: usize, key: &ObjectKey| -> BTreeSet<Incarnation> {
        effects[at]
            .removes
            .iter()
            .filter_map(|resource| match resource {
                Resource::Object(k, incarnation) => (k == key).then_some(*incarnation),
                Resource::Column(_) => None,
            })
            .collect()
    };
    let mut pins = Vec::new();
    for (step, fx) in effects.iter().enumerate() {
        for (number, requirement) in fx.requires.iter().enumerate() {
            let key = requirement.key();
            let Some(all) = removers.get(key) else {
                continue;
            };
            // Each arm is the edge builder's own rule for the remover.
            let (target, gap) = match requirement {
                Requirement::Absent(_) => (None, false),
                Requirement::ReleaseGap(_) => (None, true),
                Requirement::NotBoundTo { target, .. } => (Some(target), false),
                Requirement::Exists(_)
                | Requirement::Is(..)
                | Requirement::Holds(_)
                | Requirement::Bound(..)
                | Requirement::Reads(_)
                | Requirement::BeforeRewrite(_) => continue,
            };
            let answering: Vec<usize> = all
                .iter()
                .copied()
                .filter(|&at| {
                    target.is_none_or(|target| {
                        super::edges::may_bind(&effects[at], key, Incarnation::Base, target)
                    })
                })
                .collect();
            // A release gap needs another step to bring the object back.
            // A remover that makes the object again in the same step restores
            // it at once, so it opens no gap whatever else creates it.
            let opens = |remover: usize| {
                !gap || creators.get(key).is_some_and(|c| {
                    !c.contains(&remover) && c.iter().any(|&c| c != remover && c != step)
                })
            };
            // A step that answers its own requirement keeps it.
            let Some(&original) = answering.first().filter(|&&at| at != step) else {
                continue;
            };
            // The incarnation is the one the builder's remover states, never
            // one read from where it came in the plan; every other choice
            // states the same.
            let stated = ends(original, key);
            let eligible: Vec<usize> = answering
                .into_iter()
                .filter(|&at| at != step && ends(at, key) == stated && opens(at))
                .collect();
            // A remover that cannot open the gap answers nothing, so the
            // gap waits for the first that can once the removers may run in
            // another order (#3308).
            let Some(&lowest) = eligible.first() else {
                continue;
            };
            let successors = if gap {
                by_id(creators.get(key).map_or_else(Vec::new, |c| {
                    c.iter().copied().filter(|&c| c != step).collect()
                }))
            } else {
                Vec::new()
            };
            pins.push(Pin {
                step,
                number,
                key: key.clone(),
                original,
                lowest,
                eligible,
                successors,
            });
        }
    }
    let mut readers = Vec::new();
    for (step, fx) in effects.iter().enumerate() {
        for (number, requirement) in fx.requires.iter().enumerate() {
            let Requirement::Exists(key) = requirement else {
                continue;
            };
            // `removers` holds only objects that may relax.
            let others = |steps: Option<&Vec<usize>>| {
                by_id(steps.map_or_else(Vec::new, |steps| {
                    steps.iter().copied().filter(|&at| at != step).collect()
                }))
            };
            let removers_of = |key: &ObjectKey| removers.get(key).map_or(&[][..], Vec::as_slice);
            let creators = others(creators.get(key));
            let removers = others(removers.get(key));
            // The builder's own test for an ambiguous `Exists`.
            if !creators.is_empty() && !removers.is_empty() {
                let removes_first = removers_of(key).first() == Some(&step);
                readers.push(Reader {
                    step,
                    number,
                    creators,
                    removers,
                    key: key.clone(),
                    removes_first,
                });
            }
        }
    }
    Relaxable {
        chains: chains
            .into_iter()
            .map(|(resource, steps)| (resource, by_id(steps)))
            .collect(),
        pins,
        readers,
    }
}

#[cfg(test)]
#[path = "lifetime_tests.rs"]
mod tests;
