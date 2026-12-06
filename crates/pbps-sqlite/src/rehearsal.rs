//! The rehearsal's engine half (item 6 of #2950, DEC-2950.16): the scratch the
//! plan's statements run on, and the checks the statements do not make.
//!
//! The rehearsal itself is the engine-neutral `rehearse_in` of the command line:
//! it runs the plan as an apply runs it on a scratch, reads the scratch back and
//! compares it with the declarations, so it cannot disagree with `plan` about what
//! a difference is. What is SQLite's is here.
//!
//! **The scratch is a copy of the database's own pages** ([`scratch`]), made in
//! this process, in memory, on the linked library: nothing is started, nothing is
//! configured, and nothing is vouched for. The schema is exact (a function, a
//! collation or a virtual-table module the library lacks cannot be replayed from
//! text and is copied all the same) and the rows are there, so the engine itself
//! refuses what depends on them.
//!
//! **What the copy holds of the ledger** is whatever the file holds: the state
//! table's rows, the lock row, the environment identifier. Nothing reads them. A
//! rehearsal runs the plan's own statements and never `record`, `lock` or
//! `release`, which are an apply's, and the scratch is dropped when the rehearsal
//! ends. A lock taken on the copy would not be the file's (the sidecar is not
//! copied).
//!
//! **What a statement does not check** ([`resolution`]): a view that names what is
//! gone, a default calling a function that does not exist, a trigger that names
//! what is gone, a foreign key to a column that is no key. SQLite accepts them when they are declared and refuses
//! them when they are used, so a plan that leaves one behind runs every statement
//! and ends with a database that fails later. A trigger `UPDATE OF` a column
//! that is gone is accepted too and never fails: it stops firing for it. Asked
//! before the plan and again after it on the copy, so only what the plan broke
//! is the plan's.

use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use pbps_db::DbError;
use pbps_db::sqlite::{Connection, Record};
use pbps_model::escape::Escaped;
use pbps_model::{Change, ChangeSet, ColumnChange, TableChange};

use crate::pragma::{self, foreign_key_list, table_list, table_xinfo};
use crate::state::{BUSY_WAIT, waiting};
use crate::{catalog, ident};

/// The most a copy may take, in bytes: 512 MiB. A larger database is refused, and
/// the rehearsal is turned off by the operator, never skipped by the tool.
pub const SCRATCH_LIMIT: u64 = 512 * 1024 * 1024;

fn mib(bytes: u64) -> String {
    format!("{:.1} MiB", bytes as f64 / (1024.0 * 1024.0))
}

/// What every refusal ends with: the one way out, and what it records.
const WAY_OUT: &str = "Turn the rehearsal off with `--no-rehearse`; the plan is then recorded as \
                       not rehearsed.";

/// A copy of `target` for the rehearsal to run on, or the reason there is none.
///
/// `Refused` above `limit` (the size is read first, then enforced again on what
/// is copied: a database that grows past it during the copy is refused and the
/// partial copy dropped), and a busy database is the library's busy code with the
/// sentence that says what to do. `target` is not changed: no setting, no wait, no
/// transaction, no byte of the file.
pub fn scratch(target: &Connection, limit: u64) -> Result<Connection, DbError> {
    scratch_within(target, limit, BUSY_WAIT)
}

/// [`scratch`] with the wait given, so a test need not wait five seconds.
pub(crate) fn scratch_within(
    target: &Connection,
    limit: u64,
    wait: Duration,
) -> Result<Connection, DbError> {
    let library = target.version()?;
    let what = format!(
        "the rehearsal runs the plan on a copy of this database made in this process, in \
         memory, on SQLite {library}"
    );
    let size = waiting(target, wait, || target.size())
        .map_err(|error| explain_copy(error, &what, limit, wait))?;
    if size > limit {
        return Err(DbError::Refused(format!(
            "{what}, and the database is {} where a copy may be {} at most, so this plan \
             cannot be rehearsed. {WAY_OUT}",
            mib(size),
            mib(limit)
        )));
    }
    target
        .copy_to_memory(limit, wait)
        .map_err(|error| explain_copy(error, &what, limit, wait))
}

/// What a failed copy is told to the operator as: a refusal from the copy itself
/// is a database that grew past the limit after its size was read, and the busy
/// code is a database that was not free for the whole wait.
fn explain_copy(error: DbError, what: &str, limit: u64, wait: Duration) -> DbError {
    if matches!(error, DbError::Refused(_)) {
        return DbError::Refused(format!(
            "{what}, and the database grew past {} or changed its page size while it was \
             copied. Run again, or {WAY_OUT}",
            mib(limit)
        ));
    }
    let busy = error
        .server_error_code()
        .and_then(|code| code.parse::<u32>().ok())
        .is_some_and(|code| code & 0xff == 5);
    if busy {
        return error.context(format!(
            "{what}, and the database stayed busy for {} s while it was read or copied: another \
             connection is writing it, or this connection is inside a write transaction. Run \
             again when it is free. {WAY_OUT}",
            wait.as_secs_f64()
        ));
    }
    error
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Detail {
    /// The engine's own words for what failed.
    Failed(String),
    /// A count of rows.
    Rows(u64),
    /// The question could not be put: what it needs is itself broken (a key
    /// check that fails counts no row; a view whose columns cannot be read has
    /// no update to compile). It is a third answer, neither "resolves" nor
    /// "fails", and it is recorded because an answer that is absent reads as a
    /// clean one: once a plan mends what stood in the way, what was there all
    /// along is counted for the first time (#3021).
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Unresolved {
    what: &'static str,
    /// As it is shown: the names the database has when it is asked.
    name: String,
    /// What it is a finding about, part by part, so that a finding from before
    /// a plan can be found again under the names the plan gave.
    about: Vec<About>,
    detail: Detail,
}

/// One part of what a finding is about.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum About {
    /// A table or a view.
    Table(String),
    /// A column of a table.
    Column(String, String),
    /// Which write of a trigger's owner.
    Write(&'static str),
    /// A trigger, by its name, which is one namespace for the database.
    Trigger(String),
}

/// The names a plan changes, so that what failed before it under one name is
/// not counted as new under the other. Names are compared as SQLite compares
/// them, without ASCII case.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Renamed {
    /// A table's name before the plan and after it.
    tables: Vec<(String, String)>,
    /// A column's table as the plan leaves it named, then its name before and after.
    columns: Vec<(String, String, String)>,
}

impl Renamed {
    /// The table and column renames of `plan`.
    #[must_use]
    pub fn of(plan: &ChangeSet) -> Self {
        let mut renamed = Self::default();
        for planned in &plan.changes {
            // Every other change renames nothing the findings are named by.
            if let Change::Table(TableChange::RenameTable { from, to, .. }) = &planned.change {
                renamed.tables.push((from.name.clone(), to.name.clone()));
            }
            if let Change::Column(ColumnChange::RenameColumn {
                table, from, to, ..
            }) = &planned.change
            {
                renamed.columns.push((
                    table.name.clone(),
                    from.raw().to_owned(),
                    to.raw().to_owned(),
                ));
            }
        }
        renamed
    }

    fn table(&self, before: &str) -> String {
        self.tables
            .iter()
            .find(|(from, _)| from.eq_ignore_ascii_case(before))
            .map_or_else(|| before.to_owned(), |(_, to)| to.clone())
    }

    /// `about`, a part of a finding from before the plan, under the plan's names.
    fn after(&self, about: &About) -> About {
        #[cfg(test)]
        RENAMED_PARTS.with(|count| count.set(count.get() + 1));
        match about {
            About::Table(table) => About::Table(self.table(table)),
            About::Column(table, column) => {
                let table = self.table(table);
                let column = self
                    .columns
                    .iter()
                    .find(|(of, from, _)| {
                        of.eq_ignore_ascii_case(&table) && from.eq_ignore_ascii_case(column)
                    })
                    .map_or_else(|| column.clone(), |(_, _, to)| to.clone());
                About::Column(table, column)
            }
            About::Write(kind) => About::Write(kind),
            About::Trigger(name) => About::Trigger(name.clone()),
        }
    }
}

#[cfg(test)]
thread_local! {
    /// How often this thread named a part of an earlier finding after a plan.
    static RENAMED_PARTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// How many parts it handed to lookups among the unknowns.
    static FRONT_PARTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// How many stored trigger heads this thread tokenized.
    static STORED_HEADS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

impl About {
    /// This part as a key: names without ASCII case, as SQLite compares them.
    fn folded(mut self) -> Self {
        match &mut self {
            About::Table(name) | About::Trigger(name) => name.make_ascii_lowercase(),
            About::Column(table, column) => {
                table.make_ascii_lowercase();
                column.make_ascii_lowercase();
            }
            About::Write(_) => {}
        }
        self
    }
}

/// A finding's kind and what it is about.
type Key = (&'static str, Vec<About>);

/// The unknowns from before a plan, by kind and then by how many parts each is
/// about: only fronts of those lengths are looked up. A foreign key's finding is
/// about every column on both sides, and looking up each of its fronts grew with
/// the square of the key's width.
type Unknowns = BTreeMap<&'static str, BTreeMap<usize, BTreeSet<Vec<About>>>>;

/// The findings from before a plan, under the names the plan gave: the first
/// answer about each key, and apart from those the unknowns. Looked up and never
/// searched: one trigger's list makes a finding for each missing name, so a
/// search of them all for each later finding grew with the square of the list.
fn keyed<'a>(before: &'a Resolution, renamed: &Renamed) -> (BTreeMap<Key, &'a Detail>, Unknowns) {
    let (mut answers, mut unknowns) = (BTreeMap::new(), Unknowns::new());
    for item in &before.0 {
        let about = item.about.iter().map(|part| renamed.after(part).folded());
        let about: Vec<About> = about.collect();
        if item.detail == Detail::Unknown {
            let of_kind = unknowns.entry(item.what).or_default();
            of_kind.entry(about.len()).or_default().insert(about);
        } else {
            answers.entry((item.what, about)).or_insert(&item.detail);
        }
    }
    (answers, unknowns)
}

fn key_of(item: &Unresolved) -> Key {
    let about = item.about.iter().cloned().map(About::folded);
    (item.what, about.collect())
}

/// Whether `item`'s question could not be put before the plan: an unknown of the
/// same kind about the same things, or about the first of them (every key of a
/// table at once).
fn unknown(unknowns: &Unknowns, item: &Unresolved) -> bool {
    unknowns.get(item.what).is_some_and(|of_kind| {
        let (_, about) = key_of(item);
        of_kind.iter().any(|(&length, known)| {
            about.get(..length).is_some_and(|front| {
                #[cfg(test)]
                FRONT_PARTS.with(|count| count.set(count.get() + length));
                known.contains(front)
            })
        })
    })
}

/// What does not resolve in a database now. Compare two with [`Resolution::new_since`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Resolution(Vec<Unresolved>);

/// Selects from every view, evaluates every column default, compiles a write to
/// everything that has a trigger, reads each trigger's `UPDATE OF` list against
/// the columns it is over and checks each table's foreign keys, on `scratch`.
/// Nothing is written. An engine refusal is a finding, not an
/// error: it is the thing being asked.
///
/// What there is to ask of is read with the catalog's pragmas as statements
/// ([`crate::pragma`]): a table named like a pragma's function would answer a
/// `SELECT` from it in its place, and an empty one would read as "no views, no
/// tables", so everything resolves.
pub fn resolution(scratch: &Connection) -> Result<Resolution, DbError> {
    let mut found = Vec::new();
    let mut broken_views: Vec<String> = Vec::new();
    // Read once: the pragma walks the whole schema, asked for one name too (the
    // bundled library), and nothing here changes what it answers.
    let tables = pragma::by_name(pragma::tables(scratch)?, table_list::NAME)?;
    for name in &listed(&tables, "view")? {
        let sql = format!("SELECT * FROM main.{} LIMIT 0", quote(name));
        if let Err(error) = scratch.query(&sql, &[]) {
            found.push(failed(
                "view",
                name.to_owned(),
                vec![About::Table(name.to_owned())],
                &error,
            ));
            broken_views.push(name.to_owned());
        }
    }
    // A virtual table's columns are not asked of (its module may be missing), nor
    // a shadow table's; a generated column has no default.
    for table in &listed(&tables, "table")? {
        for column in &visible_columns(scratch, table)? {
            let name = column.text(table_xinfo::NAME)?;
            let Some(default) = column.optional_text(table_xinfo::DEFAULT)? else {
                continue;
            };
            // A line feed before the closing parenthesis, so a default that ends
            // in a `--` comment does not swallow it.
            if let Err(error) = scratch.query(&format!("SELECT ({default}\n)"), &[]) {
                found.push(failed(
                    "default",
                    format!("{table}.{name}"),
                    vec![About::Column(table.clone(), name.to_owned())],
                    &error,
                ));
            }
        }
    }
    // Read and tokenized once, for every check that asks of a trigger's head.
    let stored = stored_triggers(scratch)?;
    triggers(scratch, &stored, &broken_views, &mut found)?;
    watched(scratch, &stored, &tables, &broken_views, &mut found)?;
    // Asked table by table: a key the engine cannot check (a parent column that
    // is no key) fails the whole pragma, and one answer for the database would
    // hide a second such table behind the first.
    for table in &listed(&tables, "table")? {
        let keys = pragma::foreign_keys(scratch, table)?;
        if keys.is_empty() {
            continue;
        }
        // One answer for a table with a key: its check, and a write compiled
        // for it, on that condition alone. A check with no child row has
        // nothing to look a parent up for, so a parent that is gone goes unsaid
        // (measured) until the next insert fails. And the two are **one**
        // finding, the check's words first: asked apart, or the write only when
        // the check passed, what never compiled (a default the library cannot
        // evaluate) reads as new once a plan takes an orphaned or uncheckable
        // key away.
        let insert = format!("EXPLAIN INSERT INTO main.{} DEFAULT VALUES", quote(table));
        let written = scratch.query(&insert, &[]).err();
        let checked = scratch.query(
            &format!("PRAGMA main.foreign_key_check({})", quote(table)),
            &[],
        );
        if let Some(error) = checked.as_ref().err().or(written.as_ref()) {
            found.push(failed(
                "foreign keys",
                table.to_owned(),
                vec![About::Table(table.to_owned())],
                error,
            ));
        }
        match checked {
            // Not "no orphan row": none could be counted, for any key.
            Err(_) => found.push(Unresolved {
                what: "foreign key",
                name: table.to_owned(),
                about: vec![About::Table(table.to_owned())],
                detail: Detail::Unknown,
            }),
            Ok(rows) => {
                // Counted for each key and not for each parent: a plan that
                // replaces one key to a parent by another over other columns
                // can leave as many orphan rows as there were, and they are
                // not the ones there were.
                let mut counts: std::collections::BTreeMap<i64, u64> = Default::default();
                for row in &rows {
                    *counts.entry(row.integer(3)?).or_default() += 1;
                }
                for (id, rows) in counts {
                    let (mut parent, mut from, mut to) = (String::new(), Vec::new(), Vec::new());
                    for key in &keys {
                        if key.integer(foreign_key_list::ID)? == id {
                            key.text(foreign_key_list::TABLE)?.clone_into(&mut parent);
                            from.push(key.text(foreign_key_list::FROM)?.to_owned());
                            // Absent when the key names no parent column (the
                            // parent's primary key is meant).
                            to.extend(key.optional_text(foreign_key_list::TO)?.map(str::to_owned));
                        }
                    }
                    let mut about =
                        vec![About::Table(table.to_owned()), About::Table(parent.clone())];
                    about.extend(
                        from.iter()
                            .map(|c| About::Column(table.to_owned(), c.clone())),
                    );
                    about.extend(to.iter().map(|c| About::Column(parent.clone(), c.clone())));
                    found.push(Unresolved {
                        what: "foreign key",
                        name: format!(
                            "{table}({}) -> {parent}({})",
                            from.join(", "),
                            to.join(", ")
                        ),
                        about,
                        detail: Detail::Rows(rows),
                    });
                }
            }
        }
    }
    Ok(Resolution(found))
}

/// Compiles, and does not run, a write of each kind to every table and view
/// that has a trigger. The reader compares a trigger as text, so a trigger that
/// names what is gone is accepted by every statement and fails the
/// application's next write to its table. `EXPLAIN` compiles the trigger's program with the
/// statement (measured: `no such table: main.gone`) and writes nothing.
///
/// A view's columns are read only when the view itself resolved: the pragma of a
/// broken view fails, and that view is a finding already.
fn triggers(
    scratch: &Connection,
    stored: &[Stored],
    broken_views: &[String],
    found: &mut Vec<Unresolved>,
) -> Result<(), DbError> {
    // Each owner once, in the order the engine sorts names.
    let owners: BTreeSet<&str> = stored
        .iter()
        .map(|trigger| trigger.owner.as_str())
        .collect();
    for owner in owners {
        // A view takes a write only of a kind it has an `INSTEAD OF` trigger for
        // (measured: the others are refused as writes to a view, with no trigger
        // at fault), so only those are asked of it. A table takes every kind.
        let asked = view_writes(scratch, stored, owner)?;
        let asks = |kind: &str| asked.as_ref().is_none_or(|view| view.kinds.contains(kind));
        // A trigger whose head is not read may fire for any other write: those
        // are unknown, neither asked on a guess nor passed as clean.
        if asked.as_ref().is_some_and(|view| view.unread) {
            for kind in ["insert", "delete", "update"] {
                if !asks(kind) {
                    found.push(unasked(owner, kind));
                }
            }
        }
        let mut writes = Vec::new();
        for kind in ["insert", "delete"] {
            if asks(kind) {
                writes.extend(write(scratch, owner, kind)?.map(|sql| (kind, sql)));
            }
        }
        // A trigger's owner is stored as the trigger wrote it, and a view's name
        // as the view did: one name to the engine, whatever the case.
        let broken = broken_views
            .iter()
            .any(|view| view.eq_ignore_ascii_case(owner));
        if asks("update") && broken {
            found.push(unasked(owner, "update"));
        }
        if asks("update") && !broken {
            writes.extend(write(scratch, owner, "update")?.map(|sql| ("update", sql)));
        }
        for (kind, sql) in writes {
            if let Err(error) = scratch.query(&sql, &[]) {
                found.push(failed(
                    "trigger",
                    format!("{owner} ({kind})"),
                    vec![About::Table(owner.to_owned()), About::Write(kind)],
                    &error,
                ));
            }
        }
    }
    Ok(())
}

/// A name in a trigger's `UPDATE OF` list that what the trigger is on does not
/// have. SQLite takes such a trigger and never fires it for that name, so no
/// compile of a write says it (#3017). `validate` refuses one of a declared
/// trigger on a table (#3158); a view's columns are not in the model, and are
/// read here.
///
/// Neither a head that cannot be read nor a view whose columns cannot be is a
/// trigger with no list: both are [`Detail::Unknown`]. An unread head is unknown
/// for the whole trigger. Of an unresolved view the head is read, and each name
/// it lists is unknown, so that a name a plan adds is still the plan's.
fn watched(
    scratch: &Connection,
    stored: &[Stored],
    tables: &[Record],
    broken_views: &[String],
    found: &mut Vec<Unresolved>,
) -> Result<(), DbError> {
    let broken: BTreeSet<_> = broken_views.iter().map(|view| ident::fold(view)).collect();
    let mut without_rowid = BTreeSet::new();
    for row in tables {
        if row.integer(table_list::WITHOUT_ROWID)? != 0 {
            without_rowid.insert(ident::fold(row.text(table_list::NAME)?).into_owned());
        }
    }
    // One reading of each table or view for all the triggers on it, however
    // each spells it.
    let mut owners: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for trigger in stored {
        let (name, owner) = (trigger.name.as_str(), trigger.owner.as_str());
        let about = vec![
            About::Table(owner.to_owned()),
            About::Trigger(name.to_owned()),
        ];
        let said = |about: Vec<About>, detail| Unresolved {
            what: "update list of trigger",
            name: name.to_owned(),
            about,
            detail,
        };
        let of_column = |column: &str| {
            let mut about = about.clone();
            about.push(About::Column(owner.to_owned(), column.to_owned()));
            about
        };
        let Some(head) = &trigger.head else {
            found.push(said(about, Detail::Unknown));
            continue;
        };
        // The engine keeps a list as it was written and compares its names
        // without case, so a name listed in two cases is one name, and the
        // first spelling stands for it.
        let mut seen = BTreeSet::new();
        let update_of: Vec<&String> = head
            .update_of
            .iter()
            .filter(|column| seen.insert(ident::fold(column).into_owned()))
            .collect();
        if update_of.is_empty() {
            continue;
        }
        if broken.contains(&ident::fold(owner)) {
            for column in update_of {
                found.push(said(of_column(column), Detail::Unknown));
            }
            continue;
        }
        let listable = match owners.entry(ident::fold(owner).into_owned()) {
            Entry::Occupied(read) => read.into_mut(),
            Entry::Vacant(new) => {
                let rowid = !without_rowid.contains(new.key());
                new.insert(listable(scratch, owner, rowid)?)
            }
        };
        for column in update_of {
            if listable.contains(ident::fold(column).as_ref()) {
                continue;
            }
            let why = format!(
                "it is `UPDATE OF {column}` and `{owner}` has no such column, so SQLite \
                 never fires it for that name"
            );
            found.push(said(of_column(column), Detail::Failed(why)));
        }
    }
    Ok(())
}

/// Every name a trigger on `owner` can list and fire for, folded: its columns,
/// and the three names of the rowid. **A rowid name is not a missing column**:
/// `UPDATE OF` fires for it where no column takes it, on a view too, whose rowid
/// can be written and not read (measured). A `WITHOUT ROWID` table has none,
/// which is where `rowid` is false.
///
/// That the update of [`write`] sets the columns only, and so never compiles a
/// trigger `OF` a rowid name, is another matter (#3347).
fn listable(scratch: &Connection, owner: &str, rowid: bool) -> Result<BTreeSet<String>, DbError> {
    let mut names = BTreeSet::new();
    for column in &pragma::columns(scratch, owner)? {
        names.insert(ident::fold(column.text(table_xinfo::NAME)?).into_owned());
    }
    if rowid {
        names.extend(["rowid", "_rowid_", "oid"].map(str::to_owned));
    }
    Ok(names)
}

/// One write of `kind` (`insert`, `delete` or `update`) to the table or view
/// `owner`, as a statement that compiles the triggers it fires and runs none of
/// them. `None` for an update of a relation with no column a statement can set,
/// and for any other `kind`. An update reads the relation's columns, which
/// fails for a view that does not resolve.
pub(crate) fn write(
    scratch: &Connection,
    owner: &str,
    kind: &str,
) -> Result<Option<String>, DbError> {
    let target = format!("main.{}", quote(owner));
    Ok(match kind {
        "insert" => Some(format!("EXPLAIN INSERT INTO {target} DEFAULT VALUES")),
        "delete" => Some(format!("EXPLAIN DELETE FROM {target}")),
        "update" => {
            // Every column is set to itself, so a trigger `OF` any column fires.
            let mut sets = Vec::new();
            for column in &visible_columns(scratch, owner)? {
                let name = quote(column.text(table_xinfo::NAME)?);
                sets.push(format!("{name} = {name}"));
            }
            (!sets.is_empty()).then(|| format!("EXPLAIN UPDATE {target} SET {}", sets.join(", ")))
        }
        _ => None,
    })
}

/// A trigger's write that was not asked: no finding, and not clean either.
fn unasked(owner: &str, kind: &'static str) -> Unresolved {
    Unresolved {
        what: "trigger",
        name: format!("{owner} ({kind})"),
        about: vec![About::Table(owner.to_owned()), About::Write(kind)],
        detail: Detail::Unknown,
    }
}

/// What the triggers of one view are fired by.
struct ViewWrites {
    kinds: BTreeSet<&'static str>,
    /// Whether one of them has a head that is not read.
    unread: bool,
}

/// The writes the view `owner` has a trigger for, or `None` when
/// `owner` is a table (which takes every kind).
fn view_writes(
    scratch: &Connection,
    stored: &[Stored],
    owner: &str,
) -> Result<Option<ViewWrites>, DbError> {
    let name = [pbps_db::sqlite::Value::Text(owner.to_owned())];
    let views = scratch.query(
        "SELECT 1 FROM sqlite_schema WHERE type = 'view' AND name = ?1 COLLATE NOCASE",
        &name,
    )?;
    if views.is_empty() {
        return Ok(None);
    }
    let mut view = ViewWrites {
        kinds: BTreeSet::new(),
        unread: false,
    };
    for trigger in stored
        .iter()
        .filter(|trigger| trigger.owner.eq_ignore_ascii_case(owner))
    {
        match &trigger.head {
            Some(head) => {
                view.kinds.insert(head.event);
            }
            None => view.unread = true,
        }
    }
    Ok(Some(view))
}

/// A trigger as `sqlite_schema` stores it, with its head read once: the tokenizer
/// walks the whole statement, body included, so each check of a resolution that
/// asks of a head is handed this one and does not read it again.
struct Stored {
    name: String,
    owner: String,
    /// `None` where the head is not read.
    head: Option<catalog::text::TriggerHead>,
}

/// Every trigger of the database, by name.
fn stored_triggers(scratch: &Connection) -> Result<Vec<Stored>, DbError> {
    let rows = scratch.query(
        "SELECT name, tbl_name, sql FROM sqlite_schema WHERE type = 'trigger' ORDER BY name",
        &[],
    )?;
    let mut stored = Vec::new();
    for row in &rows {
        let name = row.text(0)?;
        stored.push(Stored {
            name: name.to_owned(),
            owner: row.text(1)?.to_owned(),
            head: stored_head(name, row.optional_text(2)?),
        });
    }
    Ok(stored)
}

/// The head of a trigger as `sqlite_schema` stores it, read by the tokenizer the
/// catalog is read with. No second scan of the text: one would differ from it on
/// where a word starts, and take a word of the body for the event.
fn stored_head(name: &str, sql: Option<&str>) -> Option<catalog::text::TriggerHead> {
    #[cfg(test)]
    STORED_HEADS.with(|count| count.set(count.get() + 1));
    sql.and_then(|sql| catalog::text::trigger(name, sql).ok())
        .and_then(|text| catalog::text::trigger_head(&text.definition))
}

fn failed(what: &'static str, name: String, about: Vec<About>, error: &DbError) -> Unresolved {
    Unresolved {
        what,
        name,
        about,
        detail: Detail::Failed(error.to_string()),
    }
}

/// The names `tables`, a [`pragma::tables`] reading, holds under one kind
/// (`table` or `view`), in its order.
fn listed(tables: &[Record], kind: &str) -> Result<Vec<String>, DbError> {
    let mut names = Vec::new();
    for row in tables {
        if row.text(table_list::KIND)? == kind {
            names.push(row.text(table_list::NAME)?.to_owned());
        }
    }
    Ok(names)
}

/// The columns of a table or view of `main` that a statement can name (not a
/// generated one, nor one hidden to a virtual table), in the table's order.
fn visible_columns(scratch: &Connection, of: &str) -> Result<Vec<Record>, DbError> {
    let mut kept = Vec::new();
    for column in pragma::sorted(pragma::columns(scratch, of)?, |column| {
        column.integer(table_xinfo::CID)
    })? {
        if column.integer(table_xinfo::HIDDEN)? == 0 {
            kept.push(column);
        }
    }
    Ok(kept)
}

pub(crate) fn quote(name: &str) -> String {
    ["\"", &name.replace('"', "\"\""), "\""].concat()
}

impl Resolution {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.iter().all(|item| item.detail == Detail::Unknown)
    }

    /// One line for each thing that does not resolve, as a note and not a
    /// refusal: asked of the resolution from before a plan, it is what was
    /// already broken, which [`Resolution::new_since`] does not charge the plan
    /// with.
    #[must_use]
    pub fn failing(&self) -> Vec<String> {
        self.0.iter().filter_map(failing_line).collect()
    }

    /// One line for each thing that fails now and could not be asked before the
    /// plan: not charged to the plan by [`Resolution::new_since`], and not known
    /// to be older than it either. A note beside [`Resolution::failing`].
    #[must_use]
    pub fn not_compared(&self, before: &Resolution, renamed: &Renamed) -> Vec<String> {
        self.classified(before, renamed).0
    }

    /// One line for each thing that fails now and did not fail before: what the
    /// plan broke. What failed before the plan and fails after it is not the
    /// plan's, **whatever the two sentences say**: a view over a function the
    /// library lacks fails before every plan, and the engine's words are not
    /// compared, because they quote names a plan may change and are the
    /// engine's to reword (#3016). So a thing already broken that a plan breaks
    /// in another way is not reported here; it did not work before the plan
    /// either, and [`Resolution::failing`] of the one from before names it.
    /// Foreign-key rows count only the ones added, for each key. And what could
    /// not be asked before the plan is not the plan's because it can be asked
    /// after it: absent, failing and unknown are three answers (#3021), and
    /// [`Resolution::not_compared`] names those.
    ///
    /// `renamed` is what the plan renames: a finding from before is looked for
    /// under the names the plan gave, so rows that had no parent in `p` are not
    /// new rows without a parent in `p2` when the plan only renamed the table.
    #[must_use]
    pub fn new_since(&self, before: &Resolution, renamed: &Renamed) -> Vec<String> {
        self.classified(before, renamed).1
    }

    /// Each answer once, against `before`: what failed now and could not be
    /// asked then ([`Resolution::not_compared`]), and what the plan broke
    /// ([`Resolution::new_since`], whose words these are). One pass, so the
    /// answers from before are keyed once however the verdict is asked.
    fn classified(&self, before: &Resolution, renamed: &Renamed) -> (Vec<String>, Vec<String>) {
        let (before, unknowns) = keyed(before, renamed);
        let (mut not_compared, mut lines) = (Vec::new(), Vec::new());
        for item in &self.0 {
            if item.detail == Detail::Unknown {
                continue;
            }
            if unknown(&unknowns, item) {
                not_compared.extend(failing_line(item));
                continue;
            }
            match (&item.detail, before.get(&key_of(item)).copied()) {
                (Detail::Failed(_), Some(Detail::Failed(_))) => {}
                (Detail::Failed(now), _) => lines.push(match item.what {
                    "update list of trigger" => format!(
                        "the trigger `{}` does not fire for all it lists after the plan: {}",
                        Escaped(&item.name),
                        Escaped(now)
                    ),
                    "view" => format!(
                        "the view `{}` cannot be selected from after the plan: {}",
                        Escaped(&item.name),
                        Escaped(now)
                    ),
                    "default" => format!(
                        "the default of `{}` cannot be evaluated after the plan: {}",
                        Escaped(&item.name),
                        Escaped(now)
                    ),
                    "trigger" => format!(
                        "a trigger does not compile for the write `{}` after the plan: {}",
                        Escaped(&item.name),
                        Escaped(now)
                    ),
                    _ => format!(
                        "the foreign keys of `{}` cannot be checked, or a row cannot be inserted, after \
                         the plan: {}",
                        Escaped(&item.name),
                        Escaped(now)
                    ),
                }),
                (Detail::Unknown, _) => {}
                (Detail::Rows(now), Some(Detail::Rows(was))) if now <= was => {}
                (Detail::Rows(now), was) => {
                    let new = now
                        - was.map_or(0, |was| match was {
                            Detail::Rows(n) => *n,
                            Detail::Failed(_) | Detail::Unknown => 0,
                        });
                    lines.push(format!(
                        "{new} more row(s) have no parent in `{}` after the plan",
                        Escaped(&item.name)
                    ));
                }
            }
        }
        (not_compared, lines)
    }
}

/// How [`Resolution::failing`] words one answer; none for one that could not
/// be asked, which is a line of its own where what stands in its way is said.
fn failing_line(item: &Unresolved) -> Option<String> {
    match &item.detail {
        Detail::Failed(words) => Some(format!(
            "{} `{}` does not resolve: {}",
            item.what,
            Escaped(&item.name),
            Escaped(words)
        )),
        Detail::Rows(rows) => Some(format!(
            "{rows} row(s) have no parent in `{}`",
            Escaped(&item.name)
        )),
        Detail::Unknown => None,
    }
}

/// What [`compare`] found, one line for each thing.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Compared {
    /// What did not resolve before the plan ([`Resolution::failing`]).
    pub already: Vec<String>,
    /// What fails now and could not be asked before
    /// ([`Resolution::not_compared`]).
    pub not_compared: Vec<String>,
    /// What the plan broke ([`Resolution::new_since`]); empty for a plan that
    /// broke nothing.
    pub broken: Vec<String>,
}

/// The verdict on a database a plan has run on, against `before`, which the
/// caller took with [`resolution`] on the same database ahead of the plan's
/// first statement. It is the rehearsal's sequence, and **the rehearsal's
/// verdict is taken with enforcement on**.
///
/// **Taken with enforcement off it is not reliable.** No foreign key check or
/// action is compiled into a statement then (measured). So a parent gone from
/// under a child with no rows goes unsaid, and so does a write that reaches
/// such a child through a trigger. And with either setting
/// [`Resolution::new_since`] compares a table's findings, not each key's: where
/// one key of a table had already failed, another that the plan breaks is not
/// reported. Where the verdict for a table rebuild is taken is #3265.
pub fn compare(
    database: &Connection,
    before: &Resolution,
    plan: &ChangeSet,
) -> Result<Compared, DbError> {
    let after = resolution(database)?;
    let (not_compared, broken) = after.classified(before, &Renamed::of(plan));
    Ok(Compared {
        already: before.failing(),
        not_compared,
        broken,
    })
}

#[cfg(test)]
mod tests;
