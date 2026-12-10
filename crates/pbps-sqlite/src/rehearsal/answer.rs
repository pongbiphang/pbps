//! What one write did, before a plan and after it, and what the plan is charged
//! with (#3379, DEC-3379.1).
//!
//! A write is a statement: a relation, a kind (`insert`, `delete`, `update`) and,
//! for an update, the one name it sets. The rehearsal asks each of them and keeps
//! **one answer** for it, made in one place ([`Relation::record`] from `writes()`)
//! and read in one place ([`verdict`]). Before this, the answer was recorded four
//! ways (an item that failed, an item that was unknown, membership of a set of
//! what was asked, and nothing at all) and read in seven places, and every review
//! round found a state that one reader took for "it worked".
//!
//! **A trigger has the same shape and the same record** (DEC-3379.2): what it did
//! when it was asked is a [`Triggered`], looked up for a trigger that fails after
//! the plan as it was before it (a [`BeforeTrigger`]), and told by
//! [`verdict_of_trigger`]. It shares the [`Book`], the renames ([`Backward`]) and
//! [`Told`] with the writes, and nothing else: a trigger has no name it is set
//! to, no kind, and no server.

use std::collections::{BTreeMap, BTreeSet};

use super::{Renamed, fires};
use crate::catalog::text::TriggerHead;
use crate::ident;

#[cfg(test)]
thread_local! {
    /// How many writes this thread looked up as they were before a plan.
    pub(super) static ANSWERED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// How many views this thread compared the list of triggers of, before a plan
    /// and after it, to decide whether a refused write could have been served.
    pub(super) static LISTS_COMPARED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// How many triggers this thread looked up as they were before a plan.
    pub(super) static TRIGGERS_ANSWERED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// How many [`Trigger`]s (a head cloned, folded and sorted) this thread built.
    pub(super) static TRIGGERS_BUILT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// What one write did when it was asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Written {
    /// It compiled. One statement compiles every trigger it fires, so each of
    /// them compiled with it.
    Compiled,
    /// It did not compile, in the engine's own words, which name no trigger.
    Failed(String),
    /// The engine refused it as the view's own (`cannot modify v because it is a
    /// view`), and **every trigger of the view has a head the reader reads**, none
    /// of which fires for the write. The engine says that where no trigger of the
    /// kind (for an update, of the name) serves the write, so nothing fires it: it
    /// is neither a failure nor a pass.
    RefusedAsView,
    /// The same words, on a view that has a trigger whose head the reader cannot
    /// parse. **Nothing shows whose refusal it is** (DEC-3379.1, M1 as amended
    /// 2026-12-10): a trigger that serves the write and whose body writes its own
    /// view in a way no trigger serves makes the engine say the same words of the
    /// body, and a plan that then adds the trigger the body needs turns the
    /// refusal into a failure that was there already. So it is neither the view's
    /// own, which is known, nor a failure.
    RefusedUnattributed,
    /// The engine refused it by the kind of the relation: a shadow table on a
    /// defensive connection, a virtual table whose module has no way to write.
    /// Nothing compiled and nothing failed.
    RefusedUnwritable,
    /// The relation's columns could not be read (a view that does not resolve, a
    /// virtual table whose module is not there): none of its writes was asked.
    RelationUnreadable,
}

/// What a write that fails after the plan was **before** it, under the plan's
/// renames. `Written` holds what can be made after a plan too: after it
/// everything is asked, so the answers below that are not `Was` only exist about
/// before.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Before {
    Was(Written),
    /// It compiled, on a view, and a trigger of the view served it: the one thing
    /// `Was(Written::Compiled)` says of a table. Carries whether a trigger that
    /// served it is still on the view after the plan (#3405).
    Served(Still),
    /// The relation was asked and this name was not: a column or a name of the
    /// rowid the plan adds, or one the engine could not set (a generated or hidden
    /// column the plan makes ordinary). Carries what the same kind of write did on
    /// the relation's other names.
    NameNotAsked(KindWas),
    /// There was no such relation before the plan: the plan makes it, or renames
    /// another away from this name.
    NoSuchRelation,
}

/// Whether a trigger that served a write on a view before the plan is on the view
/// after it. A trigger is the same trigger by its name, folded: one that was
/// moved to another relation or made again under another name is one the plan
/// dropped (a trigger's identity is its relation and its name, and a rename is a
/// drop and an add), and a drop is declared.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Still {
    /// At least one is, under the name the database has now: the plan changed it,
    /// and it no longer serves the write.
    There(Vec<String>),
    /// None is: the plan dropped what served the write.
    Gone,
    /// What served the write cannot be named, because no trigger of the view
    /// whose head is read fires for it (a head the reader cannot parse served
    /// it): neither there nor gone.
    Unknown,
}

/// What the other writes of one kind on one relation did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum KindWas {
    /// None failed: they compiled, or were refused by the view or by the kind.
    AllWorked,
    /// One failed at least. A failure of a new name may be the old break reached
    /// by one more path, and what is known before the plan cannot tell: a stated
    /// limit (DEC-3347.1), kept as a note.
    SomeFailed,
}

/// What a write that fails after the plan is told as.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Told {
    /// It failed before the plan, whatever the two sentences say.
    Old,
    /// The plan's: a refusal.
    ThePlans,
    /// It could not be compared: a note.
    NotCompared,
    /// A view took it before the plan, and a trigger that served it was changed
    /// so that it no longer does: a note (#3405).
    NoLongerServed,
    /// Nothing to tell: the write does not fail after the plan.
    Silent,
}

/// What the plan is charged with for one write: **one match, with no wildcard
/// arm** (the workspace denies one), so that a new state is a compile error here.
/// The table is DEC-3379.1's, and a test reads it from there.
pub(super) fn verdict(before: &Before, after: &Written) -> Told {
    match after {
        Written::Failed(_) => match before {
            Before::Was(was) => match was {
                // It worked, and does not now.
                Written::Compiled => Told::ThePlans,
                // Old, though the words may differ: they quote names a plan may
                // change and are the engine's to reword (#3016).
                Written::Failed(_) => Told::Old,
                // Nothing fired it, and now something fails it: the plan added
                // the trigger, or changed what a trigger writes.
                Written::RefusedAsView => Told::ThePlans,
                // The engine refused it, and an unread head may be what refused
                // it: the failure now may be a break that was there before the
                // plan, which this answer cannot tell from the plan's own. A note,
                // as before M1.
                Written::RefusedUnattributed => Told::NotCompared,
                // **The table is the plan's own** (the maintainer's cell M2). A
                // module's refusal belongs to the kind of its relation, so a
                // write of this name that fails now is on a table the plan put
                // in its place: the write was never accepted, so it is not an old
                // break, and it is the plan's to answer for.
                Written::RefusedUnwritable => Told::ThePlans,
                // Nothing could be asked, so nothing is old and nothing is new.
                Written::RelationUnreadable => Told::NotCompared,
            },
            // A trigger served it, and something fails now: as for a write that
            // compiled.
            Before::Served(Still::There(_) | Still::Gone | Still::Unknown) => Told::ThePlans,
            // No write of the kind failed on any name asked. That is not the same as
            // "all compiled": some may have been refused as the view's own or the
            // module's, or unattributed (a head of the view is not read), so a name
            // the plan adds that fails is charged to the plan, as on
            // `origin/master`. **That is right where the plan's own trigger is the
            // route into an old break** (the plan's A5), **and wrong where an unread
            // trigger's old body is what fails**: its words were hidden behind the
            // view's own refusal until a plan lifted it, and the new name only
            // shows it. The table cannot tell the two apart: a stated limit
            // (DEC-3379.1, N12), answered by the design of #3427.
            Before::NameNotAsked(KindWas::AllWorked) => Told::ThePlans,
            Before::NameNotAsked(KindWas::SomeFailed) => Told::NotCompared,
            Before::NoSuchRelation => Told::ThePlans,
        },
        // A write that compiles says nothing, a mended failure included.
        Written::Compiled => Told::Silent,
        // A view that cannot be written is no failure. **A plan that drops the
        // trigger that served a write declares it**: the drop is what the user
        // asked for, so a write that worked and is now refused as the view's own is
        // silent. **One that changes the trigger so that it no longer serves the
        // write is told** (the maintainer's cell M5, amended 2026-12-10): the
        // trigger is still there, and what it no longer does is not what a drop
        // says. A write whose server cannot be named, or that no trigger served
        // (a table the plan replaced by a view), is not told.
        Written::RefusedAsView => match before {
            Before::Served(Still::There(_)) => Told::NoLongerServed,
            Before::Served(Still::Gone | Still::Unknown)
            | Before::Was(
                Written::Compiled
                | Written::Failed(_)
                | Written::RefusedAsView
                | Written::RefusedUnattributed
                | Written::RefusedUnwritable
                | Written::RelationUnreadable,
            )
            | Before::NameNotAsked(KindWas::AllWorked | KindWas::SomeFailed)
            | Before::NoSuchRelation => Told::Silent,
        },
        // **Silent whatever the write was**: nothing shows the refusal is the
        // view's own, so a plan is not told it stopped a trigger from serving the
        // write (a note names a trigger and a refusal it can stand behind), and
        // nothing is told of a write that did not fail.
        Written::RefusedUnattributed => Told::Silent,
        Written::RefusedUnwritable => Told::Silent,
        // The relation's own finding says it (a view that cannot be selected from).
        Written::RelationUnreadable => Told::Silent,
    }
}

/// What one trigger did when it was asked: by a write that fires it, or alone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Triggered {
    /// Nothing asked of it failed: a write that fires it compiled, it compiled
    /// alone, or no write asked fires it (it is **dormant**, and a plan that wakes
    /// it is charged with what it then does: DEC-3379.2).
    Worked,
    /// It does not compile with its siblings silent, in the engine's own words.
    Failed(String),
    /// It could not be asked: its head is not read, its relation is not read, it
    /// cannot be asked alone (a connection that may not write, a relation that
    /// refuses writes by its kind), or nothing could judge it. **One answer
    /// whatever the reason**: no cell depends on it. The seam of #3427 (an unread
    /// head) is here and in `Written::RefusedUnattributed`, and this answer adds no
    /// reason to either.
    Unknown,
}

/// What a trigger that fails after the plan was **before** it, under the plan's
/// renames.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum BeforeTrigger {
    Was(Triggered),
    /// No trigger of this name was on the relation before the plan: the plan makes
    /// it, moves it, or took the name of a relation it renamed away. A trigger's
    /// identity is its relation and its name.
    NoSuchTrigger,
}

/// What the plan is charged with for one trigger: **one match, with no wildcard
/// arm**. Only a trigger that fails after the plan says anything; the table is
/// DEC-3379.2's, and a test reads it from there. It never returns
/// [`Told::NoLongerServed`], which is a write's.
pub(super) fn verdict_of_trigger(before: &BeforeTrigger, after: &Triggered) -> Told {
    match after {
        Triggered::Failed(_) => match before {
            // It worked, or nothing asked it, and it fails now: the plan broke it
            // or woke it.
            BeforeTrigger::Was(Triggered::Worked) => Told::ThePlans,
            // Old, whatever the two sentences say (#3016).
            BeforeTrigger::Was(Triggered::Failed(_)) => Told::Old,
            // It could not be asked before: neither old nor new.
            BeforeTrigger::Was(Triggered::Unknown) => Told::NotCompared,
            BeforeTrigger::NoSuchTrigger => Told::ThePlans,
        },
        // What cannot be asked after is said by its relation's own finding, and
        // what works says nothing, a mended failure included.
        Triggered::Worked | Triggered::Unknown => Told::Silent,
    }
}

/// One answer that is not a plain compile, in the order it was asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Recorded {
    pub(super) kind: &'static str,
    /// The column an update sets, or the rowid's name it sets.
    pub(super) name: Option<String>,
    pub(super) written: Written,
}

/// A write that does not compile, as a line tells it.
#[derive(Debug, Clone, Copy)]
pub(super) struct Failure<'a> {
    pub(super) table: &'a str,
    pub(super) kind: &'static str,
    pub(super) name: Option<&'a str>,
    pub(super) words: &'a str,
    pub(super) written: &'a Written,
    /// The triggers of the relation as the plan leaves it.
    pub(super) triggers: &'a [Trigger],
}

/// A write refused as the view's own, as it is looked up to see whether the plan
/// stopped serving it.
#[derive(Debug, Clone, Copy)]
pub(super) struct Refusal<'a> {
    pub(super) table: &'a str,
    pub(super) kind: &'static str,
    pub(super) name: Option<&'a str>,
    pub(super) written: &'a Written,
    /// The triggers of the view as the plan leaves it.
    pub(super) triggers: &'a [Trigger],
}

/// A trigger that fails alone, as a line tells it.
#[derive(Debug, Clone, Copy)]
pub(super) struct TriggerFailure<'a> {
    /// The relation, as the database names it (what its other lines name), and
    /// not as the trigger's `ON` clause spells it: SQLite keeps that spelling in
    /// `tbl_name`, and the line says what master said.
    pub(super) table: &'a str,
    pub(super) name: &'a str,
    /// The kind of write it is on (`insert`, `delete`, `update`), the link to the
    /// write's line.
    pub(super) event: &'static str,
    pub(super) words: &'a str,
}

/// One trigger whose answer is not `Worked`, in the order it was asked.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Answered {
    name: String,
    event: &'static str,
    triggered: Triggered,
}

impl Recorded {
    fn failure<'a>(&'a self, relation: &'a Relation) -> Option<Failure<'a>> {
        match &self.written {
            Written::Failed(words) => Some(Failure {
                table: &relation.name,
                kind: self.kind,
                name: self.name.as_deref(),
                words,
                written: &self.written,
                triggers: relation.view.as_deref().unwrap_or(&[]),
            }),
            Written::Compiled
            | Written::RefusedAsView
            | Written::RefusedUnattributed
            | Written::RefusedUnwritable
            | Written::RelationUnreadable => None,
        }
    }

    fn refusal<'a>(&'a self, relation: &'a Relation) -> Option<Refusal<'a>> {
        match &self.written {
            Written::RefusedAsView => Some(Refusal {
                table: &relation.name,
                kind: self.kind,
                name: self.name.as_deref(),
                written: &self.written,
                triggers: relation.view.as_deref().unwrap_or(&[]),
            }),
            Written::Compiled
            | Written::Failed(_)
            | Written::RefusedUnattributed
            | Written::RefusedUnwritable
            | Written::RelationUnreadable => None,
        }
    }
}

/// One trigger of a relation, as the rehearsal read it: by its name, and by the
/// head where the reader could parse it. The body is not here: a trigger that
/// changes only its body serves what it served.
///
/// **Two are the same by their folded name and their folded head** (#3422): the
/// name as written is for the words of a line and is not compared, and the names
/// of an `UPDATE OF` list are folded, sorted and made one each when it is made, so
/// that a trigger made again in another case, or with its list respelled, is not
/// a change.
#[derive(Debug, Clone, Eq)]
pub(super) struct Trigger {
    /// As the database names it, for the words of a line.
    name: String,
    /// Folded, which is what two triggers are compared by.
    key: String,
    /// `None` where the head is not read: it may serve any write.
    head: Option<TriggerHead>,
}

impl PartialEq for Trigger {
    fn eq(&self, other: &Self) -> bool {
        self.key == other.key && self.head == other.head
    }
}

impl Trigger {
    pub(super) fn new(name: &str, head: Option<&TriggerHead>) -> Self {
        #[cfg(test)]
        TRIGGERS_BUILT.with(|count| count.set(count.get() + 1));
        let head = head.map(|head| {
            let mut head = head.clone();
            for listed in &mut head.update_of {
                *listed = ident::fold(listed).into_owned();
            }
            head.update_of.sort();
            head.update_of.dedup();
            head
        });
        Self {
            name: name.to_owned(),
            key: ident::fold(name).into_owned(),
            head,
        }
    }
}

/// What was asked of one relation, and what each write answered.
///
/// A write that compiled leaves no entry: it is the default of a write that was
/// asked, and `names` and the kinds say that it was.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Relation {
    /// As the database names it, for the words of a line.
    pub(super) name: String,
    /// `false`: its columns could not be read, and none of its writes was asked.
    readable: bool,
    /// The names an update was asked of, folded. A name not here was not asked.
    /// It is a membership test and has no order: the order a line lists names in
    /// is that of `answers`.
    names: BTreeSet<String>,
    /// Every write that did not simply compile, **in the order it was asked**:
    /// the order is the one a line lists its names in.
    pub(super) answers: Vec<Recorded>,
    /// `answers` by kind and folded name, for the lookup of one write.
    at: BTreeMap<(&'static str, Option<String>), usize>,
    /// The kinds with a failed answer, so that what the kind did needs no scan.
    failed: BTreeSet<&'static str>,
    /// **Only a view has this**: its triggers with the heads the reader read, by
    /// folded name, which say what served a compiled write and which writes a plan
    /// stopped serving. `None` for everything else. A table has no `Trigger` at
    /// all (nothing asks which write one of its triggers serves), so no head of
    /// one is cloned, folded or kept, and none can be read as "unread" (#3458).
    view: Option<Vec<Trigger>>,
    /// The folded name of every trigger of the relation, sorted: what "no such
    /// trigger" is told against. All a table needs of its triggers.
    trigger_keys: Vec<String>,
    /// Every trigger whose answer is not `Worked`, **in the order it was asked**.
    /// A trigger in `triggers` and not here worked.
    told: Vec<Answered>,
    /// `told` by folded name, for the lookup of one trigger.
    told_at: BTreeMap<String, usize>,
}

impl Relation {
    pub(super) fn unreadable(name: &str) -> Self {
        Self::new(name, false)
    }

    pub(super) fn readable(name: &str) -> Self {
        Self::new(name, true)
    }

    fn new(name: &str, readable: bool) -> Self {
        Self {
            name: name.to_owned(),
            readable,
            names: BTreeSet::new(),
            answers: Vec::new(),
            at: BTreeMap::new(),
            failed: BTreeSet::new(),
            view: None,
            trigger_keys: Vec::new(),
            told: Vec::new(),
            told_at: BTreeMap::new(),
        }
    }

    /// It has the triggers of these folded names.
    pub(super) fn has_triggers(&mut self, mut keys: Vec<String>) {
        keys.sort();
        self.trigger_keys = keys;
    }

    /// It is a view with these triggers: a write it compiled was served by one of
    /// them.
    pub(super) fn is_a_view(&mut self, mut triggers: Vec<Trigger>) {
        triggers.sort_by(|a, b| a.key.cmp(&b.key));
        self.view = Some(triggers);
    }

    /// What the trigger `name` answered for `event`, unless it worked.
    pub(super) fn tell(&mut self, name: &str, event: &'static str, triggered: Triggered) {
        if triggered == Triggered::Worked {
            return;
        }
        self.told_at
            .insert(ident::fold(name).into_owned(), self.told.len());
        self.told.push(Answered {
            name: name.to_owned(),
            event,
            triggered,
        });
    }

    /// What the trigger of this folded name was, as this relation answered it.
    fn trigger_was(&self, key: &str) -> BeforeTrigger {
        if let Some(at) = self.told_at.get(key) {
            return BeforeTrigger::Was(self.told[*at].triggered.clone());
        }
        match self
            .trigger_keys
            .binary_search_by(|trigger| trigger.as_str().cmp(key))
        {
            Ok(_) => BeforeTrigger::Was(Triggered::Worked),
            Err(_) => BeforeTrigger::NoSuchTrigger,
        }
    }

    /// An update of `name` was asked.
    pub(super) fn asked(&mut self, name: &str) {
        self.names.insert(ident::fold(name).into_owned());
    }

    /// What the write answered, unless it compiled.
    pub(super) fn record(&mut self, kind: &'static str, name: Option<&str>, written: Written) {
        if matches!(written, Written::Failed(_)) {
            self.failed.insert(kind);
        }
        let key = (kind, name.map(|name| ident::fold(name).into_owned()));
        self.at.insert(key, self.answers.len());
        self.answers.push(Recorded {
            kind,
            name: name.map(str::to_owned),
            written,
        });
    }

    fn written(&self, kind: &'static str, name: Option<&str>) -> Written {
        let key = (kind, name.map(|name| ident::fold(name).into_owned()));
        // No entry is a write that compiled, and only because it was asked: the
        // caller has checked the name against `names`, and an insert and a delete
        // are asked of every relation read, so absence here is never "not asked".
        self.at
            .get(&key)
            .map_or(Written::Compiled, |at| self.answers[*at].written.clone())
    }

    /// What a write of a view that compiled was served by, against the triggers
    /// the view has after the plan (sorted by folded name): none for a relation
    /// that is not a view, whose compiled write is just that.
    fn served(&self, kind: &'static str, name: Option<&str>, now: &[Trigger]) -> Option<Still> {
        let triggers = self.view.as_deref()?;
        let mut servers = triggers
            .iter()
            .filter(|trigger| {
                trigger
                    .head
                    .as_ref()
                    .is_some_and(|head| fires(head, kind, name))
            })
            .peekable();
        // The engine compiled the write, so something served it; if no trigger
        // whose head is read does, it cannot be named, and **that is not gone**.
        if servers.peek().is_none() {
            return Some(Still::Unknown);
        }
        let there: Vec<String> = servers
            .filter_map(|server| {
                let at = now.binary_search_by(|now| now.key.cmp(&server.key)).ok()?;
                Some(now[at].name.clone())
            })
            .collect();
        Some(if there.is_empty() {
            Still::Gone
        } else {
            Still::There(there)
        })
    }

    /// What `written` of this relation, which was a write before the plan, is.
    fn before(
        &self,
        written: Written,
        kind: &'static str,
        name: Option<&str>,
        now: &[Trigger],
    ) -> Before {
        match written {
            Written::Compiled => self
                .served(kind, name, now)
                .map_or(Before::Was(Written::Compiled), Before::Served),
            Written::Failed(_)
            | Written::RefusedAsView
            | Written::RefusedUnattributed
            | Written::RefusedUnwritable
            | Written::RelationUnreadable => Before::Was(written),
        }
    }

    fn kind_was(&self, kind: &'static str) -> KindWas {
        if self.failed.contains(kind) {
            KindWas::SomeFailed
        } else {
            KindWas::AllWorked
        }
    }
}

/// What was asked of every relation of a database, in the order it was listed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Book {
    list: Vec<Relation>,
    /// By folded name.
    index: BTreeMap<String, usize>,
    /// The triggers no relation of the listing owns (a hand-edited schema), by
    /// folded owner and name: each could not be asked.
    strays: BTreeSet<(String, String)>,
}

impl Book {
    pub(super) fn push(&mut self, relation: Relation) {
        self.index
            .insert(ident::fold(&relation.name).into_owned(), self.list.len());
        self.list.push(relation);
    }

    /// A trigger no relation of the listing owns: it could not be asked.
    pub(super) fn stray(&mut self, owner: &str, name: &str) {
        self.strays.insert((
            ident::fold(owner).into_owned(),
            ident::fold(name).into_owned(),
        ));
    }

    /// Every trigger that fails alone, in the order it was asked.
    pub(super) fn trigger_failures(&self) -> impl Iterator<Item = TriggerFailure<'_>> {
        self.list.iter().flat_map(|relation| {
            relation
                .told
                .iter()
                .filter_map(move |one| match &one.triggered {
                    Triggered::Failed(words) => Some(TriggerFailure {
                        table: &relation.name,
                        name: &one.name,
                        event: one.event,
                        words,
                    }),
                    Triggered::Worked | Triggered::Unknown => None,
                })
        })
    }

    /// Every write that does not compile, in the order it was asked.
    pub(super) fn failures(&self) -> impl Iterator<Item = Failure<'_>> {
        let each = self.list.iter().flat_map(|relation| {
            relation
                .answers
                .iter()
                .map(move |one| one.failure(relation))
        });
        each.flatten()
    }

    /// Every write refused as the view's own, on a view whose triggers the plan
    /// changed, in the order it was asked. **A view whose triggers are the same
    /// before and after is not looked at, and neither is one that has none**:
    /// what served a write is gone with the last trigger (a drop, which is
    /// declared), and a view that serves what it served refuses nothing it took.
    pub(super) fn refusals<'a>(&'a self, before: &'a Book) -> impl Iterator<Item = Refusal<'a>> {
        let changed = self.list.iter().filter(|relation| {
            let triggers = relation.view.as_deref().unwrap_or(&[]);
            !triggers.is_empty() && !before.same_triggers(relation)
        });
        changed
            .flat_map(|relation| {
                relation
                    .answers
                    .iter()
                    .map(move |one| one.refusal(relation))
            })
            .flatten()
    }

    /// Whether the relation of this name here has the triggers `relation` has.
    fn same_triggers(&self, relation: &Relation) -> bool {
        #[cfg(test)]
        LISTS_COMPARED.with(|count| count.set(count.get() + 1));
        self.index
            .get(ident::fold(&relation.name).as_ref())
            .is_some_and(|at| self.list[*at].view == relation.view)
    }

    /// The triggers of the relation of this name, as the plan leaves them.
    #[cfg(test)]
    pub(super) fn triggers_of(&self, name: &str) -> &[Trigger] {
        self.index
            .get(ident::fold(name).as_ref())
            .map_or(&[], |at| self.list[*at].view.as_deref().unwrap_or(&[]))
    }

    /// What a trigger that fails after the plan was before it. `table` is the
    /// plan's and is looked up **backwards** through the renames, for this trigger
    /// only, as a write is.
    pub(super) fn trigger(&self, renamed: &Backward, table: &str, name: &str) -> BeforeTrigger {
        #[cfg(test)]
        TRIGGERS_ANSWERED.with(|count| count.set(count.get() + 1));
        let Some(was) = renamed.table(table) else {
            return BeforeTrigger::NoSuchTrigger;
        };
        let (was, key) = (ident::fold(&was), ident::fold(name));
        match self.index.get(was.as_ref()) {
            Some(at) => self.list[*at].trigger_was(&key),
            None if self.strays.contains(&(was.into_owned(), key.into_owned())) => {
                BeforeTrigger::Was(Triggered::Unknown)
            }
            None => BeforeTrigger::NoSuchTrigger,
        }
    }

    /// What a write that fails or is refused after the plan was before it. `table`
    /// and `name` are the plan's: they are looked up **backwards** through the
    /// renames, for this write only, so a plan that breaks nothing asks nothing of
    /// them. `now` is the triggers the relation has after the plan, which say
    /// whether what served a view's write is still there.
    pub(super) fn answer(
        &self,
        renamed: &Backward,
        table: &str,
        now: &[Trigger],
        kind: &'static str,
        name: Option<&str>,
    ) -> Before {
        #[cfg(test)]
        ANSWERED.with(|count| count.set(count.get() + 1));
        let Some(was) = renamed.table(table) else {
            return Before::NoSuchRelation;
        };
        let Some(at) = self.index.get(ident::fold(&was).as_ref()) else {
            return Before::NoSuchRelation;
        };
        let relation = &self.list[*at];
        if !relation.readable {
            return Before::Was(Written::RelationUnreadable);
        }
        let Some(name) = name else {
            return relation.before(relation.written(kind, None), kind, None, now);
        };
        let Some(was) = renamed.column(table, name) else {
            return Before::NameNotAsked(relation.kind_was(kind));
        };
        if relation.names.contains(ident::fold(&was).as_ref()) {
            relation.before(relation.written(kind, Some(&was)), kind, Some(&was), now)
        } else {
            Before::NameNotAsked(relation.kind_was(kind))
        }
    }
}

/// The plan's renames, indexed once for the backward lookup of a write that fails
/// after the plan: a name that is the `to` of a rename reads as its `from`, a name
/// that is the `from` of one was renamed away (so what bears it now is a new
/// thing), and any other name is itself. **Names are compared as SQLite compares
/// them**, without ASCII case: the keys are `ident::fold`ed, which is the same
/// comparison as the `eq_ignore_ascii_case` the forward mapping uses. Where two
/// renames share a `to`, the first one wins, as the linear search it replaces did.
///
/// It is built on the first write that fails, so a plan that breaks nothing builds
/// nothing, and a plan that breaks many pays the renames once and a lookup in a
/// map for each write, not a scan of the renames for each.
#[derive(Debug, Default)]
pub(super) struct Backward {
    /// A table's folded name after the plan, and its name before.
    tables_to: BTreeMap<String, String>,
    /// The folded names a table rename moved away from.
    tables_from: BTreeSet<String>,
    /// A column's folded table and name after the plan, and its name before.
    columns_to: BTreeMap<(String, String), String>,
    /// The folded table and name a column rename moved away from.
    columns_from: BTreeSet<(String, String)>,
}

#[cfg(test)]
thread_local! {
    /// How many times this thread indexed the renames of a plan.
    pub(super) static BACKWARD_BUILT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// How many rename entries it visited to do so.
    pub(super) static RENAMES_VISITED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

impl Backward {
    pub(super) fn of(renamed: &Renamed) -> Self {
        #[cfg(test)]
        {
            BACKWARD_BUILT.with(|count| count.set(count.get() + 1));
            let entries = renamed.tables.len() + renamed.columns.len();
            RENAMES_VISITED.with(|count| count.set(count.get() + entries));
        }
        let mut index = Self::default();
        for (from, to) in &renamed.tables {
            let to = ident::fold(to).into_owned();
            index.tables_to.entry(to).or_insert_with(|| from.clone());
            index.tables_from.insert(ident::fold(from).into_owned());
        }
        for (table, from, to) in &renamed.columns {
            let table = ident::fold(table).into_owned();
            let key = (table.clone(), ident::fold(to).into_owned());
            index.columns_to.entry(key).or_insert_with(|| from.clone());
            index
                .columns_from
                .insert((table, ident::fold(from).into_owned()));
        }
        index
    }

    /// The name `after` had before the plan, or none where the plan renamed
    /// another table away from it: **a name the plan took over is a new thing**,
    /// and reading the old table's answer under it would be wrong.
    fn table(&self, after: &str) -> Option<String> {
        let after = ident::fold(after);
        if let Some(from) = self.tables_to.get(after.as_ref()) {
            return Some(from.clone());
        }
        (!self.tables_from.contains(after.as_ref())).then(|| after.into_owned())
    }

    /// The same for a column of `table`, which is the table as the plan leaves it
    /// named.
    fn column(&self, table: &str, after: &str) -> Option<String> {
        let key = (
            ident::fold(table).into_owned(),
            ident::fold(after).into_owned(),
        );
        if let Some(from) = self.columns_to.get(&key) {
            return Some(from.clone());
        }
        (!self.columns_from.contains(&key)).then(|| after.to_owned())
    }
}
