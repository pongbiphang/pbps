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

use std::collections::{BTreeMap, BTreeSet};

use super::Renamed;
use crate::ident;

#[cfg(test)]
thread_local! {
    /// How many writes this thread looked up as they were before a plan.
    pub(super) static ANSWERED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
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
    /// view`), **whatever the heads of the view's triggers**. The engine says that
    /// only where no trigger of the kind (for an update, of the name) serves the
    /// write, so nothing fires it: it is neither a failure nor a pass. A trigger
    /// whose head the reader cannot parse that does serve it is not refused but
    /// compiled or failed, and shows as one of those. Measured (DEC-3379.1): an
    /// unread `INSTEAD OF UPDATE OF b` trigger leaves the update of `a` refused,
    /// and an unread `INSTEAD OF UPDATE` trigger with no list makes the update of
    /// every name fail with the engine's words.
    RefusedAsView,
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
/// everything is asked, so the two answers below only exist about before.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Before {
    Was(Written),
    /// The relation was asked and this name was not: a column or a name of the
    /// rowid the plan adds, or one the engine could not set (a generated or hidden
    /// column the plan makes ordinary). Carries what the same kind of write did on
    /// the relation's other names.
    NameNotAsked(KindWas),
    /// There was no such relation before the plan: the plan makes it, or renames
    /// another away from this name.
    NoSuchRelation,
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
                // **The table is the plan's own** (the maintainer's cell M2). A
                // module's refusal belongs to the kind of its relation, so a
                // write of this name that fails now is on a table the plan put
                // in its place: the write was never accepted, so it is not an old
                // break, and it is the plan's to answer for.
                Written::RefusedUnwritable => Told::ThePlans,
                // Nothing could be asked, so nothing is old and nothing is new.
                Written::RelationUnreadable => Told::NotCompared,
            },
            // No write of the kind failed on any name asked. That is not the same as
            // "all compiled": some may have been refused as the view's own or the
            // module's, which no change of a plan turns into an old break, so a
            // name the plan adds that fails is the plan's either way.
            Before::NameNotAsked(KindWas::AllWorked) => Told::ThePlans,
            Before::NameNotAsked(KindWas::SomeFailed) => Told::NotCompared,
            Before::NoSuchRelation => Told::ThePlans,
        },
        // A write that compiles says nothing, a mended failure included.
        Written::Compiled => Told::Silent,
        // A view that cannot be written is no failure, **and a plan that drops a
        // trigger, or changes it so that it no longer serves the write, is
        // declared**: the drop or the edit is what the user asked for, so a write
        // that worked and is now refused as the view's own is silent.
        Written::RefusedAsView => Told::Silent,
        Written::RefusedUnwritable => Told::Silent,
        // The relation's own finding says it (a view that cannot be selected from).
        Written::RelationUnreadable => Told::Silent,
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
}

impl Recorded {
    fn failure<'a>(&'a self, table: &'a str) -> Option<Failure<'a>> {
        match &self.written {
            Written::Failed(words) => Some(Failure {
                table,
                kind: self.kind,
                name: self.name.as_deref(),
                words,
                written: &self.written,
            }),
            Written::Compiled
            | Written::RefusedAsView
            | Written::RefusedUnwritable
            | Written::RelationUnreadable => None,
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
}

impl Book {
    pub(super) fn push(&mut self, relation: Relation) {
        self.index
            .insert(ident::fold(&relation.name).into_owned(), self.list.len());
        self.list.push(relation);
    }

    /// Every write that does not compile, in the order it was asked.
    pub(super) fn failures(&self) -> impl Iterator<Item = Failure<'_>> {
        let each = self.list.iter().flat_map(|relation| {
            let table = relation.name.as_str();
            relation.answers.iter().map(move |one| one.failure(table))
        });
        each.flatten()
    }

    /// What a write that fails after the plan was before it. `table` and `name`
    /// are the plan's: they are looked up **backwards** through the renames, for
    /// this write only, so a plan that breaks nothing asks nothing of them.
    pub(super) fn answer(
        &self,
        renamed: &Backward,
        table: &str,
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
            return Before::Was(relation.written(kind, None));
        };
        let Some(was) = renamed.column(table, name) else {
            return Before::NameNotAsked(relation.kind_was(kind));
        };
        if relation.names.contains(ident::fold(&was).as_ref()) {
            Before::Was(relation.written(kind, Some(&was)))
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
