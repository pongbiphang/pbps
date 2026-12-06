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
    /// How many statements this thread issued to ask of triggers.
    static TRIGGER_STATEMENTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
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
    let without_rowid = without_rowid(&tables)?;
    // A connection that may not write (the apply's, which only asks) cannot
    // isolate a trigger: its schema is not changed even to be put back.
    let writable = scratch
        .query("PRAGMA query_only", &[])?
        .first()
        .map_or(Ok(true), |row| row.integer(0).map(|only| only == 0))?;
    triggers(
        scratch,
        &stored,
        &without_rowid,
        &broken_views,
        writable,
        &mut found,
    )?;
    watched(scratch, &stored, &without_rowid, &broken_views, &mut found)?;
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

/// What a trigger's write is asked with, which is also what a clean answer
/// covers: the triggers whose statement is the same are fired by it together.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Gate {
    Insert,
    Delete,
    /// An update of the columns: fires a trigger with no list, and one that
    /// lists a column.
    Columns,
    /// An update of the rowid's names: fires a trigger that lists one of them.
    Rowid,
}

/// A trigger, and the one statement that fires it.
struct Ask<'a> {
    trigger: &'a Stored,
    gate: Gate,
    /// The statement that fires this trigger and no other kind of write.
    sql: String,
    /// The rowid name the statement sets, for [`Gate::Rowid`].
    rowid: Option<&'static str>,
}

/// Compiles, and does not run, the writes that fire each trigger, so that a
/// trigger that names what is gone is found: the reader compares a trigger as
/// text, so it is accepted by every statement and fails the application's next
/// write to its table. `EXPLAIN` compiles the trigger's program with the
/// statement (measured: `no such table: main.gone`) and writes nothing.
///
/// **A finding is one trigger's** (#3347). One `EXPLAIN` answers for every
/// trigger the write fires, stops at the first it cannot compile and names none,
/// so what it says of a group was a fact about whichever trigger broke first: a
/// trigger already broken before a plan hid the one the plan broke. So the group
/// is asked first, as one statement for each write that fires one of its
/// triggers, and a group that answers clean has nothing to say. Only a group that
/// fails is asked trigger by trigger ([`isolate`]), and the failure of the group
/// is never a finding itself.
///
/// What is asked is made from the triggers there are: a view is asked only the
/// writes it has an `INSTEAD OF` trigger for (measured: the others are refused
/// as writes to a view, with no trigger at fault), an update of the columns only
/// when a trigger can be fired by one, and an update of the rowid's names only
/// when a trigger lists one.
///
/// A trigger whose head is not read may fire for any write, and a trigger on a
/// view that does not resolve cannot be asked: each is unknown, neither asked on
/// a guess nor passed as clean.
fn triggers(
    scratch: &Connection,
    stored: &[Stored],
    without_rowid: &BTreeSet<String>,
    broken_views: &[String],
    writable: bool,
    found: &mut Vec<Unresolved>,
) -> Result<(), DbError> {
    // Each owner once, in the order the engine sorts names; a trigger's owner
    // is stored as the trigger wrote it, and a view's name as the view did: one
    // name to the engine, whatever the case.
    let mut owners: BTreeMap<String, Vec<&Stored>> = BTreeMap::new();
    for trigger in stored {
        let key = ident::fold(&trigger.owner).into_owned();
        owners.entry(key).or_default().push(trigger);
    }
    for (key, group) in &owners {
        let owner = group[0].owner.as_str();
        if broken_views
            .iter()
            .any(|view| ident::fold(view).as_ref() == key.as_str())
        {
            found.extend(group.iter().map(|trigger| not_asked(trigger)));
            continue;
        }
        let (read, unread): (Vec<&Stored>, Vec<&Stored>) =
            group.iter().partition(|trigger| trigger.head.is_some());
        found.extend(unread.iter().map(|trigger| not_asked(trigger)));
        let columns = columns_of(scratch, owner)?;
        let rowid = !without_rowid.contains(key);
        for event in ["insert", "delete", "update"] {
            let fired: Vec<&Stored> = read
                .iter()
                .copied()
                .filter(|trigger| {
                    trigger
                        .head
                        .as_ref()
                        .is_some_and(|head| head.event == event)
                })
                .collect();
            let asks: Vec<Ask> = fired
                .iter()
                .filter_map(|trigger| ask_of(owner, trigger, &columns, rowid))
                .collect();
            if asks.is_empty() {
                continue;
            }
            let Some(error) = failure(scratch, owner, &asks, &columns) else {
                continue;
            };
            if writable {
                isolate(scratch, owner, &fired, &unread, &asks, found)?;
            } else {
                blame_group(owner, &asks, &error, found);
            }
        }
    }
    Ok(())
}

/// The statement that fires `trigger`, or `None` where none can: a list of
/// names it never fires for (missing, or generated, or the rowid's of a
/// `WITHOUT ROWID` table), which `watched` reports, and an update trigger with
/// no list on a relation with no column to set.
fn ask_of<'a>(
    owner: &str,
    trigger: &'a Stored,
    columns: &[String],
    rowid: bool,
) -> Option<Ask<'a>> {
    let head = trigger.head.as_ref()?;
    let ask = |gate, sql, rowid| Ask {
        trigger,
        gate,
        sql,
        rowid,
    };
    match head.event {
        "insert" => Some(ask(Gate::Insert, insert_statement(owner), None)),
        "delete" => Some(ask(Gate::Delete, delete_statement(owner), None)),
        _ if head.update_of.is_empty() => {
            set_every(owner, columns).map(|sql| ask(Gate::Columns, sql, None))
        }
        // One name it lists is enough to fire it: not every column and the
        // rowid's names in one statement, which a table at the engine's column
        // limit cannot take (measured).
        _ => head.update_of.iter().find_map(|name| {
            if let Some(column) = columns.iter().find(|column| ident::same(column, name)) {
                let sql = set_null(owner, &[quote(column)]);
                return Some(ask(Gate::Columns, sql, None));
            }
            let named = ROWID_NAMES.iter().find(|rowid| ident::same(rowid, name))?;
            rowid.then(|| {
                ask(
                    Gate::Rowid,
                    set_null(owner, &[(*named).to_owned()]),
                    Some(*named),
                )
            })
        }),
    }
}

/// The first refusal of the writes that fire `asks`, or `None` where they all
/// compile: one statement for each kind of write, covering every trigger of it.
/// No refusal means no trigger of the group fails.
fn failure(scratch: &Connection, owner: &str, asks: &[Ask], columns: &[String]) -> Option<DbError> {
    let mut statements = Vec::new();
    match asks[0].gate {
        Gate::Insert | Gate::Delete => statements.push(asks[0].sql.clone()),
        Gate::Columns | Gate::Rowid => {
            if asks.iter().any(|ask| ask.gate == Gate::Columns) {
                statements.extend(set_every(owner, columns));
            }
            let named: Vec<String> = ROWID_NAMES
                .iter()
                .filter(|name| asks.iter().any(|ask| ask.rowid == Some(**name)))
                .map(|name| (*name).to_owned())
                .collect();
            if !named.is_empty() {
                statements.push(set_null(owner, &named));
            }
        }
    }
    statements.iter().find_map(|sql| compile(scratch, sql))
}

/// Where a trigger cannot be asked alone, every trigger of the failing group is
/// charged with its failure, in words that say the engine did not say which. A
/// trigger broken before the plan and still broken is old, as it is when asked
/// alone; what is lost is only that it hides, here, another of its group that
/// the plan breaks, as one failing write did before a finding was a trigger's.
fn blame_group(owner: &str, asks: &[Ask], error: &DbError, found: &mut Vec<Unresolved>) {
    let names: Vec<String> = asks
        .iter()
        .map(|ask| format!("`{}`", ask.trigger.name))
        .collect();
    let said = format!(
        "{error} (the engine does not say which of {} fails, and this connection may not ask them alone)",
        names.join(", ")
    );
    for ask in asks {
        found.push(Unresolved {
            what: "trigger",
            name: ask.trigger.name.clone(),
            about: vec![
                About::Table(owner.to_owned()),
                About::Trigger(ask.trigger.name.clone()),
            ],
            detail: Detail::Failed(said.clone()),
        });
    }
}

/// Each of `asks` alone: the triggers of the write that could fire with it are
/// dropped in a savepoint, then each is made again from its stored text, asked,
/// and dropped, and the savepoint is rolled back. `CREATE TRIGGER` does not
/// compile the body (the reason a broken trigger is accepted at all), so making
/// it again asks nothing it should not. The triggers of the owner whose head is
/// not read are dropped with them, as they may fire for this write too.
///
/// There is no way to ask one trigger without this: the engine compiles all that
/// a write fires and names none in its answer (measured, with the other ways
/// tried: a `SET` of a name only one lists, `writable_schema`, and finding the
/// set by removal, which costs more).
///
/// A trigger that cannot be made again is unknown.
fn isolate(
    scratch: &Connection,
    owner: &str,
    fired: &[&Stored],
    unread: &[&Stored],
    asks: &[Ask],
    found: &mut Vec<Unresolved>,
) -> Result<(), DbError> {
    let savepoint = Savepoint::open(scratch)?;
    for trigger in fired.iter().chain(unread) {
        issue(scratch, &drop_trigger(trigger))?;
    }
    for ask in asks {
        let trigger = ask.trigger;
        let Some(sql) = &trigger.sql else {
            found.push(not_asked(trigger));
            continue;
        };
        if issue(scratch, sql).is_err() {
            found.push(not_asked(trigger));
            continue;
        }
        let answer = compile(scratch, &ask.sql);
        issue(scratch, &drop_trigger(trigger))?;
        if let Some(error) = answer {
            found.push(failed(
                "trigger",
                trigger.name.clone(),
                vec![
                    About::Table(owner.to_owned()),
                    About::Trigger(trigger.name.clone()),
                ],
                &error,
            ));
        }
    }
    savepoint.rollback()
}

fn drop_trigger(trigger: &Stored) -> String {
    format!("DROP TRIGGER main.{}", quote(&trigger.name))
}

/// A trigger that could not be asked: neither failing nor clean, and the answer
/// of one trigger and not of a write, so it excuses no other.
fn not_asked(trigger: &Stored) -> Unresolved {
    Unresolved {
        what: "trigger",
        name: trigger.name.clone(),
        about: vec![
            About::Table(trigger.owner.clone()),
            About::Trigger(trigger.name.clone()),
        ],
        detail: Detail::Unknown,
    }
}

/// A statement of the questions about triggers, compiled and not run: the
/// engine's refusal, if there is one. Counted in a test, which pins what a
/// healthy database costs.
fn compile(scratch: &Connection, sql: &str) -> Option<DbError> {
    #[cfg(test)]
    TRIGGER_STATEMENTS.with(|count| count.set(count.get() + 1));
    scratch.query(sql, &[]).err()
}

/// A statement that changes the connection's schema, for the isolation.
fn issue(scratch: &Connection, sql: &str) -> Result<(), DbError> {
    #[cfg(test)]
    TRIGGER_STATEMENTS.with(|count| count.set(count.get() + 1));
    scratch.execute_batch(sql)
}

/// The savepoint an isolation works in. **Leaving it without rolling back is not
/// a thing a caller can do**: [`Savepoint::rollback`] is the exit that reports a
/// failed rollback, and dropping it any other way (an early return on an error, a
/// panic) rolls back and releases too, where a failure of that cannot be told to
/// anyone; the error that got us there is, and a rehearsal's connection is then
/// dropped or its transaction rolled back whole.
struct Savepoint<'a> {
    scratch: &'a Connection,
    open: bool,
}

const SAVEPOINT_END: &str = "ROLLBACK TO pbps_alone; RELEASE pbps_alone";

impl<'a> Savepoint<'a> {
    fn open(scratch: &'a Connection) -> Result<Self, DbError> {
        issue(scratch, "SAVEPOINT pbps_alone")?;
        Ok(Self {
            scratch,
            open: true,
        })
    }

    fn rollback(mut self) -> Result<(), DbError> {
        self.open = false;
        issue(self.scratch, SAVEPOINT_END)
    }
}

impl Drop for Savepoint<'_> {
    fn drop(&mut self) {
        if self.open {
            let _ = issue(self.scratch, SAVEPOINT_END);
        }
    }
}

/// The folded names of the tables the engine says have no rowid.
fn without_rowid(tables: &[Record]) -> Result<BTreeSet<String>, DbError> {
    let mut names = BTreeSet::new();
    for row in tables {
        if row.integer(table_list::WITHOUT_ROWID)? != 0 {
            names.insert(ident::fold(row.text(table_list::NAME)?).into_owned());
        }
    }
    Ok(names)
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
    without_rowid: &BTreeSet<String>,
    broken_views: &[String],
    found: &mut Vec<Unresolved>,
) -> Result<(), DbError> {
    let broken: BTreeSet<_> = broken_views.iter().map(|view| ident::fold(view)).collect();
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
    Ok(match kind {
        "insert" => Some(insert_statement(owner)),
        "delete" => Some(delete_statement(owner)),
        "update" => set_every(owner, &columns_of(scratch, owner)?),
        _ => None,
    })
}

fn insert_statement(owner: &str) -> String {
    format!("EXPLAIN INSERT INTO main.{} DEFAULT VALUES", quote(owner))
}

fn delete_statement(owner: &str) -> String {
    format!("EXPLAIN DELETE FROM main.{}", quote(owner))
}

/// An update that sets every one of `columns` to itself, so a trigger `OF` any
/// of them fires; `None` where there is none to set.
fn set_every(owner: &str, columns: &[String]) -> Option<String> {
    let sets: Vec<String> = columns
        .iter()
        .map(|column| format!("{} = {}", quote(column), quote(column)))
        .collect();
    (!sets.is_empty()).then(|| {
        format!(
            "EXPLAIN UPDATE main.{} SET {}",
            quote(owner),
            sets.join(", ")
        )
    })
}

/// An update that sets each of `names` to `NULL`, which fires a trigger `OF` any
/// of them. A constant, because a view's rowid cannot be read (measured), and
/// the names are written as given, bare when they are the rowid's: quoted, a
/// name that resolves to nothing is read as a string.
fn set_null(owner: &str, names: &[String]) -> String {
    let sets: Vec<String> = names.iter().map(|name| format!("{name} = NULL")).collect();
    format!(
        "EXPLAIN UPDATE main.{} SET {}",
        quote(owner),
        sets.join(", ")
    )
}

/// The names of the columns of `owner` that a statement can set, in its order.
fn columns_of(scratch: &Connection, owner: &str) -> Result<Vec<String>, DbError> {
    visible_columns(scratch, owner)?
        .iter()
        .map(|column| Ok(column.text(table_xinfo::NAME)?.to_owned()))
        .collect()
}

/// The three names of a table's rowid, each its own name for `UPDATE OF`.
const ROWID_NAMES: [&str; 3] = ["rowid", "_rowid_", "oid"];

/// A trigger as `sqlite_schema` stores it, with its head read once: the tokenizer
/// walks the whole statement, body included, so each check of a resolution that
/// asks of a head is handed this one and does not read it again.
struct Stored {
    name: String,
    owner: String,
    /// The statement, kept to make the trigger again where it is asked alone.
    sql: Option<String>,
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
        let sql = row.optional_text(2)?;
        stored.push(Stored {
            name: name.to_owned(),
            owner: row.text(1)?.to_owned(),
            head: stored_head(name, sql),
            sql: sql.map(str::to_owned),
        });
    }
    Ok(stored)
}

/// The head of a trigger as `sqlite_schema` stores it, read by the tokenizer the
/// catalog is read with, in one pass over the stored statement. No second scan
/// of the text: one would differ from it on where a word starts, and take a word
/// of the body for the event.
fn stored_head(name: &str, sql: Option<&str>) -> Option<catalog::text::TriggerHead> {
    #[cfg(test)]
    STORED_HEADS.with(|count| count.set(count.get() + 1));
    sql.and_then(|sql| catalog::text::stored_trigger_head(name, sql))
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
                        "the trigger `{}` on `{}` does not compile after the plan: {}",
                        Escaped(&item.name),
                        Escaped(owner_of(item)),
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

/// The table or view a finding about a trigger is on.
fn owner_of(item: &Unresolved) -> &str {
    match item.about.first() {
        Some(About::Table(owner)) => owner,
        _ => "",
    }
}

/// How [`Resolution::failing`] words one answer; none for one that could not
/// be asked, which is a line of its own where what stands in its way is said.
fn failing_line(item: &Unresolved) -> Option<String> {
    match &item.detail {
        Detail::Failed(words) if item.what == "trigger" => Some(format!(
            "trigger `{}` on `{}` does not resolve: {}",
            Escaped(&item.name),
            Escaped(owner_of(item)),
            Escaped(words)
        )),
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
