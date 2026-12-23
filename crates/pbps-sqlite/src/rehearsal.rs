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
use pbps_model::{Change, ChangeSet, ColumnChange, TableChange, ValueSource};

use crate::pragma::{self, foreign_key_list, table_list, table_xinfo};
use crate::state::{BUSY_WAIT, waiting};
use crate::{catalog, ident};

mod answer;

use answer::{
    Backward, Before, Book, Failure, Refusal, Relation, Still, Told, Trigger, Triggered, Written,
    verdict, verdict_of_trigger,
};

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

/// The kind of a finding about a view that resolves as an application compiles
/// it and not with double-quoted strings off: a quoted word that names nothing
/// is read as a string there. It is told as a view is when the plan makes it so
/// of a view that read every name before it, and never as a note (DEC-3187.1).
const STRING_FOR_NAME: &str = "view (quoted word)";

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

/// The column defaults a plan writes, by the names the plan leaves (#3598).
///
/// Only these are evaluated by [`compare`]; every other default is compiled. The
/// question is the plan's own, answered by its typed changes and never by reading
/// a default's SQL: a rebuild repeats every column's default in its new `CREATE
/// TABLE`, and a rename keeps one, and neither writes it. What writes a default is
/// a column added, a default altered, or a table created.
///
/// The names those three changes carry are the declared (final) ones: the differ
/// builds them from the declared side (`schema_diff/columns.rs` for a column added
/// and a default altered, `schema_diff/tables.rs` for a table created). They are
/// the names the after-resolution reads, so they are kept as they stand and sent
/// through no rename: a name a rename gave up and a new column took again would
/// otherwise be read as the renamed one.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DefaultsWritten {
    /// Table and column, folded by [`DefaultsWritten::key`].
    columns: BTreeSet<(String, String)>,
}

impl DefaultsWritten {
    /// The defaults `plan` writes, under the names it leaves. Every kind of
    /// change is listed, and no arm is a wildcard: a new kind of change breaks
    /// the build here until it is said whether it writes a default. A rebuild's
    /// parts are entries of `plan.changes` themselves, beside the rebuild.
    #[must_use]
    pub fn of(plan: &ChangeSet) -> Self {
        let mut written = Self::default();
        for planned in &plan.changes {
            match &planned.change {
                Change::Table(table_change) => match table_change {
                    TableChange::CreateTable { name, table, .. } => {
                        for (column, definition) in &table.columns {
                            if matches!(definition.value_source, ValueSource::Default(_)) {
                                written.add(&name.name, column.raw());
                            }
                        }
                    }
                    TableChange::DropTable { .. }
                    | TableChange::RenameTable { .. }
                    | TableChange::RebuildTable { .. }
                    | TableChange::EditStoredTypes { .. } => {}
                },
                Change::Column(column_change) => match column_change {
                    ColumnChange::AddColumn {
                        table,
                        name,
                        column,
                        ..
                    } => {
                        if matches!(column.value_source, ValueSource::Default(_)) {
                            written.add(&table.name, name.raw());
                        }
                    }
                    ColumnChange::AlterColumnDefault {
                        column,
                        to: Some(_),
                        ..
                    } => written.add(&column.table.name, column.name.raw()),
                    ColumnChange::AlterColumnDefault { to: None, .. }
                    | ColumnChange::DropColumn { .. }
                    | ColumnChange::RenameColumn { .. }
                    | ColumnChange::AlterColumnType { .. }
                    | ColumnChange::AlterColumnNullability { .. }
                    | ColumnChange::AlterColumnExpression { .. }
                    | ColumnChange::AlterColumnNumbering { .. }
                    | ColumnChange::AddComputedColumn { .. }
                    | ColumnChange::DropComputedColumn { .. }
                    | ColumnChange::SetColumnDeprecated { .. } => {}
                },
                Change::TableProperty(_)
                | Change::Partition(_)
                | Change::Constraint(_)
                | Change::Index(_)
                | Change::Policy(_)
                | Change::Row(_)
                | Change::Module(_)
                | Change::Permission(_)
                | Change::TypeValue(_)
                | Change::Role(_)
                | Change::Type(_)
                | Change::Extension(_)
                | Change::Search(_) => {}
            }
        }
        written
    }

    /// The one folding, as SQLite compares names, for what is stored and what is
    /// asked.
    fn key(table: &str, column: &str) -> (String, String) {
        (table.to_ascii_lowercase(), column.to_ascii_lowercase())
    }

    fn add(&mut self, table: &str, column: &str) {
        self.columns.insert(Self::key(table, column));
    }

    fn has(&self, table: &str, column: &str) -> bool {
        self.columns.contains(&Self::key(table, column))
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
    /// The writes this thread compiled, in order, to ask whether they compile.
    static COMPILED: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
    /// How many statements this thread issued that change the schema, to ask of
    /// a trigger alone.
    static ISSUED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// How many column defaults this thread only compiled, and how many it
    /// evaluated (#3598).
    static DEFAULTS_COMPILED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static DEFAULTS_EVALUATED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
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
/// What was asked is not mapped here: only a write that fails and is not in the
/// answers needs it, and a plan that renames many columns paid for every table
/// and column it asked for the whole schema, on a healthy plan too.
fn keyed<'a>(before: &'a Resolution, renamed: &Renamed) -> (BTreeMap<Key, &'a Detail>, Unknowns) {
    let (mut answers, mut unknowns) = (BTreeMap::new(), Unknowns::new());
    for item in &before.found {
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

#[cfg(test)]
thread_local! {
    /// How often this thread ran `PRAGMA foreign_key_check` for a resolution.
    pub(crate) static FOREIGN_KEY_CHECKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// What does not resolve in a database now. Compare two with [`Resolution::new_since`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Resolution {
    /// What does not resolve, or could not be asked, but a write.
    found: Vec<Unresolved>,
    /// What each write of each relation answered (DEC-3379.1): the one record
    /// of the writes, which says what was asked as well as what failed.
    relations: Book,
    /// How many of `found` were made before the writes were asked: the lines of
    /// a trigger that fails alone are told at that point of them, which is where
    /// its finding was before it moved to `relations`, so no line changes place.
    at: usize,
    /// What was asked, so that the comparison afterwards asks the same.
    asks: Asks,
    /// The views, folded, that resolved with double-quoted strings off too. A
    /// word a plan turns into a string is the plan's only in a view that read
    /// every name before it: a view the plan creates, or one that was already
    /// quoting a string, has nothing to lose (DEC-3187.1).
    strict_views: Box<StrictViews>,
}

/// The folded names of the views that read every name with strings off. Boxed
/// whole, so that a [`Resolution`] a transaction holds stays the size it was.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct StrictViews(BTreeSet<String>);

/// One question of a view: what [`Asks`] says it may do with `sql`.
///
/// `Compiles` only prepares it, so that an in-place verdict steps no view. The
/// `LIMIT 0` select the whole resolution runs evaluated nothing where it was
/// measured, and the view is prepared all the same, so that this verdict steps
/// nothing but the catalog and a default its plan writes (DEC-3587.1,
/// DEC-3619.1). What a column default is asked is [`default_answered`]'s: run
/// where the plan writes it, and compiled everywhere else, under either `asks`
/// (#3598, #3619).
fn answered(scratch: &Connection, asks: Asks, sql: &str) -> Result<(), DbError> {
    match asks {
        Asks::CompilesAndOrphans => scratch.query(sql, &[]).map(drop),
        Asks::Compiles => scratch.prepares(sql),
    }
}

/// The question of one column default: stepped where the plan writes it, whatever
/// `asks` says of the keys, and prepared otherwise (#3598, #3619). One statement
/// for each default either way, so a default the plan leaves costs what it did.
///
/// Whether a default is run is the plan's question and the keys' is another: an
/// in-place plan writes a created table's defaults as a rebuild does, and nothing
/// else checks that they run. What `asks` leaves out is what a plan cannot cause
/// (a default it leaves is compiled), and the set a resolution taken ahead of a
/// plan is given is empty.
fn default_answered(scratch: &Connection, written: bool, sql: &str) -> Result<(), DbError> {
    if written {
        #[cfg(test)]
        DEFAULTS_EVALUATED.with(|count| count.set(count.get() + 1));
        scratch.query(sql, &[]).map(drop)
    } else {
        #[cfg(test)]
        DEFAULTS_COMPILED.with(|count| count.set(count.get() + 1));
        scratch.prepares(sql)
    }
}

/// What a resolution asks of the foreign keys of the database (#3587).
///
/// Orphan rows cost a read of every child row of every table that holds a key,
/// whatever the plan is, so they are asked only where the transaction can leave
/// one: a rebuild runs with enforcement off (DEC-2950.25). A transaction that
/// runs with enforcement on is answered by the engine at the statement, or at
/// the commit where a key is deferred, for every kind of in-place change
/// (measured, DEC-3587.1), and asks only what compiles.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Asks {
    /// Every view selected from, every write compiled, and each key's orphan
    /// rows counted: [`resolution`].
    #[default]
    CompilesAndOrphans,
    /// Everything compiled: no row of a table is read and no view is stepped. A
    /// default the plan writes is still run, by [`compare`] (#3619).
    Compiles,
}

impl Resolution {
    /// What this resolution asked.
    pub fn asked(&self) -> Asks {
        self.asks
    }
}

/// Selects from every view, compiles every column default (the ones a plan writes
/// are evaluated by [`compare`]), compiles each write
/// to every table and view, reads each trigger's `UPDATE OF` list against the
/// columns it is over and checks each table's foreign keys, on `scratch`.
/// Nothing is written. An engine refusal is a finding, not an
/// error: it is the thing being asked.
///
/// What there is to ask of is read with the catalog's pragmas as statements
/// ([`crate::pragma`]): a table named like a pragma's function would answer a
/// `SELECT` from it in its place, and an empty one would read as "no views, no
/// tables", so everything resolves.
pub fn resolution(scratch: &Connection) -> Result<Resolution, DbError> {
    resolution_asking(scratch, Asks::CompilesAndOrphans)
}

/// [`resolution`], asking what `asks` says of the foreign keys. Every default is
/// compiled: a resolution taken ahead of a plan knows no plan, and the only
/// defaults [`compare`] evaluates are the ones the plan writes (#3598).
pub fn resolution_asking(scratch: &Connection, asks: Asks) -> Result<Resolution, DbError> {
    resolution_with(scratch, asks, &DefaultsWritten::default())
}

/// [`resolution_asking`], evaluating the defaults in `written` when `asks`
/// evaluates anything, and compiling every other.
fn resolution_with(
    scratch: &Connection,
    asks: Asks,
    written: &DefaultsWritten,
) -> Result<Resolution, DbError> {
    let mut found = Vec::new();
    // Folded once, for every check that asks whether a view resolves.
    let mut broken_views: BTreeSet<String> = BTreeSet::new();
    let mut strict_views: BTreeSet<String> = BTreeSet::new();
    // Read once: the pragma walks the whole schema, asked for one name too (the
    // bundled library), and nothing here changes what it answers.
    let tables = pragma::by_name(pragma::tables(scratch)?, table_list::NAME)?;
    for name in &listed(&tables, "view")? {
        let sql = format!("SELECT * FROM main.{} LIMIT 0", quote(name));
        if let Err(error) = answered(scratch, asks, &sql) {
            found.push(failed(
                "view",
                name.to_owned(),
                vec![About::Table(name.to_owned())],
                &error,
            ));
            broken_views.insert(ident::fold(name).into_owned());
        } else if let Err(error) = scratch.prepares_without_quoted_strings(&sql) {
            // It resolves for an application's connection, which reads a quoted
            // word that names nothing as a string. Whether that is what the view
            // means is for the comparison to say: a word that was always a string
            // fails the same way before the plan and after it (DEC-3187.1).
            found.push(failed(
                STRING_FOR_NAME,
                name.to_owned(),
                vec![About::Table(name.to_owned())],
                &error,
            ));
        } else {
            strict_views.insert(ident::fold(name).into_owned());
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
            let sql = format!("SELECT ({default}\n)");
            if let Err(error) = default_answered(scratch, written.has(table, name), &sql) {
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
    let at = found.len();
    let relations = writes(
        scratch,
        &tables,
        &stored,
        &without_rowid,
        &broken_views,
        writable,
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
        let written = scratch.prepares(&insert_sql(table)).err();
        let checked = match asks {
            Asks::CompilesAndOrphans => {
                #[cfg(test)]
                FOREIGN_KEY_CHECKS.with(|count| count.set(count.get() + 1));
                Some(scratch.query(
                    &format!("PRAGMA main.foreign_key_check({})", quote(table)),
                    &[],
                ))
            }
            Asks::Compiles => None,
        };
        if let Some(error) = checked
            .as_ref()
            .and_then(|checked| checked.as_ref().err())
            .or(written.as_ref())
        {
            found.push(failed(
                "foreign keys",
                table.to_owned(),
                vec![About::Table(table.to_owned())],
                error,
            ));
        }
        match checked {
            None => {}
            // Not "no orphan row": none could be counted, for any key.
            Some(Err(_)) => found.push(Unresolved {
                what: "foreign key",
                name: table.to_owned(),
                about: vec![About::Table(table.to_owned())],
                detail: Detail::Unknown,
            }),
            Some(Ok(rows)) => {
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
    Ok(Resolution {
        found,
        relations,
        at,
        asks,
        strict_views: Box::new(StrictViews(strict_views)),
    })
}

/// One write asked of a table or view: a statement, and what it is called.
///
/// **The set is made from the columns and nothing else.** Every table and view
/// is asked an insert, a delete, an update of each column alone and an update of
/// each name of the rowid it has, whatever triggers exist (#3347). A set that
/// depended on the triggers would leave a write unasked before a plan that makes
/// it asked, and an unasked answer is not a clean one: it would read as "worked
/// before".
struct Ask {
    /// `insert`, `delete` or `update`.
    kind: &'static str,
    /// The column an update sets, or the rowid's name it sets; none for an insert
    /// or a delete.
    name: Option<String>,
    sql: String,
}

/// The columns of a table or view, read once for all its writes.
struct Columns {
    /// Those a statement can set, in the table's order.
    writable: Vec<String>,
    /// Every name a column of any kind takes, folded: a generated column named
    /// like the rowid shadows it and cannot be set.
    declared: BTreeSet<String>,
}

impl Columns {
    fn of(scratch: &Connection, owner: &str) -> Result<Self, DbError> {
        let rows = pragma::sorted(pragma::columns(scratch, owner)?, |column| {
            column.integer(table_xinfo::CID)
        })?;
        let (mut writable, mut declared) = (Vec::new(), BTreeSet::new());
        for column in &rows {
            let name = column.text(table_xinfo::NAME)?;
            declared.insert(ident::fold(name).into_owned());
            if column.integer(table_xinfo::HIDDEN)? == 0 {
                writable.push(name.to_owned());
            }
        }
        Ok(Self { writable, declared })
    }
}

/// The writes asked of `owner`. A rowid name that a column of any kind takes is
/// that column's, and a generated one cannot be set, so it is not asked; a view's
/// rowid cannot be read, so each name is set to a constant.
fn asks_of(owner: &str, columns: &Columns, rowid: bool) -> Vec<Ask> {
    let mut asks = vec![
        Ask {
            kind: "insert",
            name: None,
            sql: insert_sql(owner),
        },
        Ask {
            kind: "delete",
            name: None,
            sql: delete_sql(owner),
        },
    ];
    for column in &columns.writable {
        asks.push(Ask {
            kind: "update",
            name: Some(column.clone()),
            sql: update_sql(owner, &quote(column), &quote(column)),
        });
    }
    if rowid {
        for name in ROWID_NAMES {
            if !columns.declared.contains(name) {
                asks.push(Ask {
                    kind: "update",
                    name: Some(name.to_owned()),
                    sql: update_sql(owner, name, "NULL"),
                });
            }
        }
    }
    asks
}

/// Whether `error` is the engine's refusal of a write to the view `owner` itself,
/// which takes a write only through an `INSTEAD OF` trigger. The words name the
/// relation they refuse, so a refusal of another view (a trigger's body writing a
/// read-only view) is not this one, whatever the owner is.
fn refused_as_view(error: &DbError, owner: &str) -> bool {
    // The whole text: a view named like its end is not the owner.
    error
        .to_string()
        .eq_ignore_ascii_case(&format!("cannot modify {owner} because it is a view"))
}

/// Whether the trigger with `head` is fired by `ask`: the same kind of write, and
/// for an update one of the names it lists, or any name where it lists none, a
/// name of the rowid included (measured, on a table and on a view). A name of the
/// rowid fires a trigger that lists that name and no trigger that lists others.
fn fires(head: &catalog::text::TriggerHead, kind: &str, name: Option<&str>) -> bool {
    head.event == kind
        && (kind != "update"
            || head.update_of.is_empty()
            || head
                .update_of
                .iter()
                .any(|listed| name.is_some_and(|name| ident::same(name, listed))))
}

/// Whether `error` is the refusal of a write to the shadow or virtual table
/// `owner` itself (a module with no way to write, `fts5vocab`; a shadow table on a
/// defensive connection): by the kind and the whole text, which names the table
/// it refuses, so a trigger of another table that writes one is a failure.
fn refused_as_unwritable(error: &DbError, kind: &str, owner: &str) -> bool {
    matches!(kind, "shadow" | "virtual")
        && error
            .to_string()
            .eq_ignore_ascii_case(&format!("table {owner} may not be modified"))
}

/// A statement of the questions of this module, compiled and not run: the
/// engine's refusal, if there is one. Counted in a test, which pins what a
/// healthy database costs.
fn compile(scratch: &Connection, sql: &str) -> Option<DbError> {
    #[cfg(test)]
    COMPILED.with(|asked| asked.borrow_mut().push(sql.to_owned()));
    scratch.prepares(sql).err()
}

/// **What a write does to a database is two kinds of fact, and nothing else is
/// inferred** (#3347). The engine compiles every trigger a write fires, stops at
/// the first it cannot compile and names none. So:
///
/// - **a write** that does not compile on the schema as it is: a fact about a
///   statement, keyed by the table, the kind of write and the one name an update
///   sets, naming no trigger;
/// - **a trigger** that does not compile when it is the only trigger of its table
///   ([`isolate`]): a fact about one trigger, keyed by its name.
///
/// Each is compared with the same fact before the plan, by its own key. No finding
/// says which trigger caused a failure that another trigger shows: two rounds of
/// review found that every such rule had an input it got wrong.
///
/// A table or view whose writes all compile asks no trigger alone, which is all a
/// database with no broken trigger costs. Where the writes of an owner fail, each
/// of its triggers is asked alone. A connection that may not write cannot do
/// that (its schema is not changed even to be put back), so it keeps the writes.
///
/// A trigger whose head is not read may fire for any write, and a trigger on a
/// view that does not resolve cannot be asked: each is unknown by its name, and
/// the writes of such a relation were not asked (`Written::RelationUnreadable`),
/// neither guessed nor passed as clean.
fn writes(
    scratch: &Connection,
    tables: &[Record],
    stored: &[Stored],
    without_rowid: &BTreeSet<String>,
    broken_views: &BTreeSet<String>,
    writable: bool,
) -> Result<Book, DbError> {
    let mut book = Book::default();
    // Each owner's triggers once, under one folded name: a trigger's owner is
    // stored as the trigger wrote it, and a view's as the view did.
    let mut owners: BTreeMap<String, Vec<&Stored>> = BTreeMap::new();
    for trigger in stored {
        let key = ident::fold(&trigger.owner).into_owned();
        owners.entry(key).or_default().push(trigger);
    }
    // Every relation of the listing, whatever its kind: a kind decides how an
    // answer is read, never whether it is asked.
    for row in tables {
        let kind = row.text(table_list::KIND)?;
        let owner = &row.text(table_list::NAME)?.to_owned();
        // The engine's own tables take no write of a user's, and no trigger.
        if ident::has_reserved_prefix(owner) {
            continue;
        }
        let key = ident::fold(owner).into_owned();
        let triggers = owners.remove(&key).unwrap_or_default();
        // No column to read (a view that does not resolve; a virtual table whose
        // module is not there, by its kind, so any other error stays one): its
        // writes were not asked, and its triggers are unknown, each by name.
        let columns = if broken_views.contains(&key) {
            None
        } else {
            match Columns::of(scratch, owner) {
                Err(_) if kind == "virtual" => None,
                columns => Some(columns?),
            }
        };
        // All a table needs of its triggers is their names: only a view's heads
        // say which writes a plan stopped serving (#3458).
        let keys: Vec<String> = triggers
            .iter()
            .map(|trigger| ident::fold(&trigger.name).into_owned())
            .collect();
        let Some(columns) = columns else {
            let mut relation = Relation::unreadable(owner);
            relation.has_triggers(keys);
            for trigger in &triggers {
                tell(&mut relation, trigger, Triggered::Unknown);
            }
            book.push(relation);
            continue;
        };
        let asks = asks_of(owner, &columns, !without_rowid.contains(&key));
        let mut relation = Relation::readable(owner);
        relation.has_triggers(keys);
        if kind == "view" {
            // What serves a write of a view is what a plan can stop serving.
            relation.is_a_view(
                triggers
                    .iter()
                    .map(|trigger| Trigger::new(&trigger.name, trigger.head.as_ref()))
                    .collect(),
            );
        }
        for name in asks.iter().filter_map(|ask| ask.name.as_deref()) {
            relation.asked(name);
        }
        let (mut failing, mut refused) = (false, false);
        // The statements that compile on the schema as it is. One compiles
        // every trigger it fires, so such a trigger is proven to compile.
        let mut compiled: BTreeSet<&str> = BTreeSet::new();
        for ask in &asks {
            let Some(error) = compile(scratch, &ask.sql) else {
                compiled.insert(&ask.sql);
                continue;
            };
            // The view's own refusal is no failure, and **it is decided from
            // what is known and not from the engine's words alone**: those say
            // the same of a table whose trigger writes a read-only view, which
            // a plan can cause. It needs a view, no trigger of it fired by the
            // write, and the owner named. **A trigger whose head is not read
            // leaves it unattributed**: nothing says it does not fire, and one
            // that fires with a body that writes its own view in a way no
            // trigger serves makes the engine say the view's words of the body.
            let fired = |trigger: &&Stored| {
                trigger
                    .head
                    .as_ref()
                    .is_some_and(|h| fires(h, ask.kind, ask.name.as_deref()))
            };
            let written = if kind == "view"
                && refused_as_view(&error, owner)
                && !triggers.iter().any(fired)
            {
                if triggers.iter().any(|trigger| trigger.head.is_none()) {
                    Written::RefusedUnattributed
                } else {
                    Written::RefusedAsView
                }
            } else if refused_as_unwritable(&error, kind, owner) {
                refused = true;
                Written::RefusedUnwritable
            } else {
                failing = true;
                Written::Failed(error.to_string())
            };
            relation.record(ask.kind, ask.name.as_deref(), written);
        }
        for trigger in triggers.iter().filter(|trigger| trigger.head.is_none()) {
            tell(&mut relation, trigger, Triggered::Unknown);
        }
        // Only a trigger none of whose writes compiled is asked alone, and a
        // healthy owner does not look at which write fires which trigger.
        if !failing && !refused {
            book.push(relation);
            continue;
        }
        let unproven: Vec<&Stored> = triggers
            .iter()
            .copied()
            .filter(|trigger| {
                let mut fired = asks
                    .iter()
                    .filter(|ask| {
                        trigger
                            .head
                            .as_ref()
                            .is_some_and(|head| fires(head, ask.kind, ask.name.as_deref()))
                    })
                    .peekable();
                fired.peek().is_some() && !fired.any(|ask| compiled.contains(ask.sql.as_str()))
            })
            .collect();
        // Not asked alone where the connection may not write or the relation
        // refuses the write: each is unknown by its name.
        if !writable || refused {
            for trigger in &unproven {
                tell(&mut relation, trigger, Triggered::Unknown);
            }
        } else if !unproven.is_empty() {
            for (trigger, answer) in isolate(scratch, &unproven, &asks)? {
                tell(&mut relation, trigger, answer);
            }
        }
        book.push(relation);
    }
    // **No stored trigger leaves unrecorded**: one that no relation of the listing
    // owns is unknown by its name.
    for trigger in owners.values().flatten() {
        book.stray(&trigger.owner, &trigger.name);
    }
    Ok(book)
}

/// Each unproven trigger of `owner` alone: in a savepoint, each is replaced by a
/// twin that does nothing, then asked by the write that fires it with its own
/// text made again, and put back as a twin; the savepoint is rolled back.
/// `CREATE TRIGGER` does not compile the body (the reason a broken trigger is
/// accepted at all), so making it again asks nothing it should not.
///
/// There is no way to ask one trigger without this: the engine compiles all that
/// a write fires and names none in its answer (measured, with the other ways
/// tried: a `SET` of a name only one lists, `writable_schema`, and finding the
/// set by removal).
///
/// **A sibling is silenced, never removed.** Removing it also removes what it
/// makes possible (a view takes only the writes its triggers serve), and three
/// rounds of review each found a case where an answer could not be told from the
/// removal's. A twin has the sibling's name, timing, event and `UPDATE OF` list
/// on its relation, no `WHEN` and no body: it fires for what the sibling fired
/// for and cannot fail. A trigger a compiled write fires is proven, cannot fail
/// and is left as it is, as is one whose head is not read (it may fail, and then
/// the base state fails and the trigger is unknown).
///
/// **A trigger that fails alone is the finding, and that is all that is proved.**
/// A write that fails with every asked trigger silent fails for a reason that is
/// not one of them, so a trigger whose statement fails there too is unknown, and
/// not named (a default that calls a missing function, a foreign key to a table
/// that is gone). A write that fails only with the triggers together is the
/// write's own finding, which is already made.
fn isolate<'a>(
    scratch: &Connection,
    unproven: &[&'a Stored],
    asks: &[Ask],
) -> Result<Vec<(&'a Stored, Triggered)>, DbError> {
    let savepoint = Savepoint::open(scratch)?;
    let mut told = Vec::new();
    // Each trigger no compiled write proves does nothing, and still fires for
    // what it fired for. The others are proven, so they cannot fail, and stay as
    // they are: so does what they make possible, a view's writes among it.
    let twins: Vec<(&Stored, String)> = unproven
        .iter()
        .map(|trigger| {
            (
                *trigger,
                silent(trigger).expect("an unproven trigger has a head"),
            )
        })
        .collect();
    for (trigger, twin) in &twins {
        issue(scratch, &drop_trigger(trigger))?;
        issue(scratch, twin)?;
    }
    // A trigger is asked by the first write it fires that compiles with all of
    // them silent, so the order of its `UPDATE OF` list changes nothing; where
    // none does, it cannot be judged.
    let mut bare: BTreeMap<&str, bool> = BTreeMap::new();
    let mut fired: Vec<(&Stored, &str, &Ask)> = Vec::new();
    for (trigger, twin) in &twins {
        let head = trigger
            .head
            .as_ref()
            .expect("an unproven trigger has a head");
        let ask = asks
            .iter()
            .filter(|ask| fires(head, ask.kind, ask.name.as_deref()))
            .find(|ask| {
                *bare
                    .entry(&ask.sql)
                    .or_insert_with(|| compile(scratch, &ask.sql).is_none())
            });
        match ask {
            Some(ask) => fired.push((*trigger, twin, ask)),
            None => {
                told.push((*trigger, Triggered::Unknown));
            }
        }
    }
    for (trigger, twin, ask) in fired {
        let Some(sql) = &trigger.sql else {
            told.push((trigger, Triggered::Unknown));
            continue;
        };
        issue(scratch, &drop_trigger(trigger))?;
        if issue(scratch, sql).is_err() {
            told.push((trigger, Triggered::Unknown));
        } else {
            let answer = compile(scratch, &ask.sql);
            issue(scratch, &drop_trigger(trigger))?;
            told.push((
                trigger,
                answer.map_or(Triggered::Worked, |error| {
                    Triggered::Failed(error.to_string())
                }),
            ));
        }
        issue(scratch, twin)?;
    }
    savepoint.rollback()?;
    Ok(told)
}

/// What `trigger` answered, kept with the relation. Its event, the kind of write
/// it is on, links its line to its write's, and is empty where its head is not read.
fn tell(relation: &mut Relation, trigger: &Stored, answer: Triggered) {
    let event = trigger.head.as_ref().map_or("", |head| head.event);
    relation.tell(&trigger.name, event, answer);
}

/// The trigger as it stood, with nothing to do: the same name, timing, event and
/// `UPDATE OF` list on the same relation, and no `WHEN`. `None` where the head
/// is not read.
fn silent(trigger: &Stored) -> Option<String> {
    let head = trigger.head.as_ref()?;
    let timing = match head.timing {
        catalog::text::Timing::Before => "BEFORE",
        catalog::text::Timing::After => "AFTER",
        catalog::text::Timing::InsteadOf => "INSTEAD OF",
    };
    let list: Vec<String> = head.update_of.iter().map(|name| quote(name)).collect();
    let of = if list.is_empty() {
        String::new()
    } else {
        format!(" OF {}", list.join(", "))
    };
    Some(format!(
        "CREATE TRIGGER main.{} {timing} {}{of} ON main.{} BEGIN SELECT 1; END",
        quote(&trigger.name),
        head.event.to_uppercase(),
        quote(&trigger.owner),
    ))
}

fn drop_trigger(trigger: &Stored) -> String {
    format!("DROP TRIGGER main.{}", quote(&trigger.name))
}

/// A statement that changes the connection's schema, for the isolation.
fn issue(scratch: &Connection, sql: &str) -> Result<(), DbError> {
    #[cfg(test)]
    ISSUED.with(|count| count.set(count.get() + 1));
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
    broken_views: &BTreeSet<String>,
    found: &mut Vec<Unresolved>,
) -> Result<(), DbError> {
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
        if broken_views.contains(ident::fold(owner).as_ref()) {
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
        "insert" => Some(insert_sql(owner)),
        "delete" => Some(delete_sql(owner)),
        "update" => set_every(owner, &columns_of(scratch, owner)?),
        _ => None,
    }
    .map(|sql| format!("EXPLAIN {sql}")))
}

fn insert_sql(owner: &str) -> String {
    format!("INSERT INTO main.{} DEFAULT VALUES", quote(owner))
}

fn delete_sql(owner: &str) -> String {
    format!("DELETE FROM main.{}", quote(owner))
}

/// An update that sets `target` to `value`. A rowid's name is written bare and
/// set to a constant, because a view's rowid cannot be read (measured): quoted, a
/// name that resolves to nothing is read as a string.
fn update_sql(owner: &str, target: &str, value: &str) -> String {
    format!("UPDATE main.{} SET {target} = {value}", quote(owner))
}

/// An update that sets every one of `columns` to itself, so a trigger `OF` any
/// of them fires; `None` where there is none to set.
fn set_every(owner: &str, columns: &[String]) -> Option<String> {
    let sets: Vec<String> = columns
        .iter()
        .map(|column| format!("{} = {}", quote(column), quote(column)))
        .collect();
    (!sets.is_empty()).then(|| format!("UPDATE main.{} SET {}", quote(owner), sets.join(", ")))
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
        self.found
            .iter()
            .all(|item| item.detail == Detail::Unknown || item.what == STRING_FOR_NAME)
            && self.relations.failures().next().is_none()
    }

    /// One line for each thing that does not resolve, as a note and not a
    /// refusal: asked of the resolution from before a plan, it is what was
    /// already broken, which [`Resolution::new_since`] does not charge the plan
    /// with.
    #[must_use]
    pub fn failing(&self) -> Vec<String> {
        let triggers = || self.relations.trigger_failures();
        // What a trigger tells, a write that fails in the same words does not say
        // again.
        let told: BTreeSet<WriteKey> = triggers()
            .map(|failure| link_key(failure.table, failure.event, failure.words))
            .collect();
        // A trigger is told where its finding was made, among the others.
        let (early, late) = self.found.split_at(self.at);
        let mut lines: Vec<String> = early.iter().filter_map(failing_line).collect();
        lines.extend(
            triggers()
                .map(|failure| trigger_failing_line(failure.table, failure.name, failure.words)),
        );
        lines.extend(late.iter().filter_map(failing_line));
        lines.extend(write_lines(
            self.relations
                .failures()
                .filter(|failure| !told.contains(&write_key(failure))),
            "does not compile",
        ));
        lines
    }

    /// One line for each thing that fails now and could not be asked before the
    /// plan: not charged to the plan by [`Resolution::new_since`], and not known
    /// to be older than it either. A note beside [`Resolution::failing`].
    #[must_use]
    pub fn not_compared(&self, before: &Resolution, renamed: &Renamed) -> Vec<String> {
        self.classified(before, renamed).not_compared
    }

    /// One line for each write a view took before the plan and refuses as its own
    /// after it, because the plan changed a trigger so that it no longer serves
    /// the write (#3405): a note, and not charged to the plan, since the change is
    /// what the user declared. A trigger the plan drops is declared as well, and
    /// leaves the write unsaid.
    #[must_use]
    pub fn unserved(&self, before: &Resolution, renamed: &Renamed) -> Vec<String> {
        self.classified(before, renamed).unserved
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
        self.classified(before, renamed).broken
    }

    /// Each answer once, against `before`: what failed now and could not be
    /// asked then ([`Resolution::not_compared`]), and what the plan broke
    /// ([`Resolution::new_since`], whose words these are). One pass, so the
    /// answers from before are keyed once however the verdict is asked.
    fn classified(&self, before: &Resolution, renamed: &Renamed) -> Classified {
        let (answers, unknowns) = keyed(before, renamed);
        let (mut not_compared, mut lines) = (Vec::new(), Vec::new());
        // Writes are told after the loop, one line for a table and a kind of
        // write: an update of each column of a table is one question each.
        let (mut writes, mut unasked) = (Vec::new(), Vec::new());
        // Each thing that fails now is looked up as it was before the plan, by
        // its own name and backwards through the renames, so a plan that breaks
        // nothing looks up nothing.
        let backward = std::cell::LazyCell::new(|| Backward::of(renamed));
        // The findings made before the writes were asked, then the triggers, then
        // the findings made after them: the order they were listed in.
        let (early, late) = self.found.split_at(self.at);
        let had = &before.strict_views;
        item_lines(
            early,
            &answers,
            &unknowns,
            had,
            &mut lines,
            &mut not_compared,
        );
        // The trigger lines that stand for a write, new ones for the writes the
        // plan broke and unasked ones for the writes that could not be asked.
        let (mut told_new, mut told_unasked) = (BTreeSet::new(), BTreeSet::new());
        for failure in self.relations.trigger_failures() {
            let was = before
                .relations
                .trigger(&backward, failure.table, failure.name);
            let key = link_key(failure.table, failure.event, failure.words);
            let now = Triggered::Failed(failure.words.to_owned());
            match verdict_of_trigger(&was, &now) {
                Told::ThePlans => {
                    lines.push(trigger_broken_line(
                        failure.table,
                        failure.name,
                        failure.words,
                    ));
                    told_new.insert(key);
                }
                Told::NotCompared => {
                    not_compared.push(trigger_failing_line(
                        failure.table,
                        failure.name,
                        failure.words,
                    ));
                    told_unasked.insert(key);
                }
                // Not reached by a trigger that fails: it is not a refusal.
                Told::Old | Told::Silent | Told::NoLongerServed => {}
            }
        }
        item_lines(
            late,
            &answers,
            &unknowns,
            had,
            &mut lines,
            &mut not_compared,
        );
        for failure in self.relations.failures() {
            let was = before.relations.answer(
                &backward,
                failure.table,
                failure.triggers,
                failure.kind,
                failure.name,
            );
            match verdict(&was, failure.written) {
                Told::ThePlans => writes.push(failure),
                Told::NotCompared => unasked.push(failure),
                // Not reached by a write that fails: a refusal is no failure.
                Told::Old | Told::Silent | Told::NoLongerServed => {}
            }
        }
        // Each write a view refuses as its own is looked up only where the view's
        // triggers are not what they were, so a plan that changes none looks up
        // nothing. What served it is still there under its name, or it was dropped.
        let mut stopped = Vec::new();
        for refusal in self.relations.refusals(&before.relations) {
            let was = before.relations.answer(
                &backward,
                refusal.table,
                refusal.triggers,
                refusal.kind,
                refusal.name,
            );
            if let (Told::NoLongerServed, Before::Served(Still::There(names))) =
                (verdict(&was, refusal.written), was)
            {
                stopped.push((refusal, names));
            }
        }
        // A write that fails while a trigger of the same table and kind fails and
        // is new (or could not be asked either) says the same thing. Brevity only:
        // the trigger's line is already a refusal, or a note, so this can never
        // turn a refusal into a pass.
        lines.extend(write_lines(
            writes
                .into_iter()
                .filter(|item| !told_new.contains(&write_key(item))),
            "does not compile after the plan, though it did not fail before it",
        ));
        not_compared.extend(write_lines(
            unasked.into_iter().filter(|item| {
                let key = write_key(item);
                !told_unasked.contains(&key) && !told_new.contains(&key)
            }),
            "does not compile",
        ));
        Classified {
            not_compared,
            broken: lines,
            unserved: unserved_lines(&stopped),
        }
    }
}

/// The line each of `items` is told as, against what was found before the plan:
/// a refusal in `lines`, a note in `not_compared`, nothing for what failed before
/// (whatever the two sentences say) or could not be asked after.
fn item_lines(
    items: &[Unresolved],
    answers: &BTreeMap<Key, &Detail>,
    unknowns: &Unknowns,
    strict_before: &StrictViews,
    lines: &mut Vec<String>,
    not_compared: &mut Vec<String>,
) {
    for item in items {
        if item.detail == Detail::Unknown {
            continue;
        }
        // A quoted word the plan turns into a string is a loss only where the
        // view read every name with strings off before the plan: one the plan
        // creates, or that was already quoting a string, loses nothing.
        if item.what == STRING_FOR_NAME
            && !strict_before.0.contains(ident::fold(&item.name).as_ref())
        {
            continue;
        }
        if unknown(unknowns, item) {
            not_compared.extend(failing_line(item));
            continue;
        }
        match (&item.detail, answers.get(&key_of(item)).copied()) {
            (Detail::Failed(_), Some(Detail::Failed(_))) => {}
            (Detail::Failed(now), _) => lines.push(match item.what {
                "update list of trigger" => format!(
                    "the trigger `{}` does not fire for all it lists after the plan: {}",
                    Escaped(&item.name),
                    Escaped(now)
                ),
                "view" | STRING_FOR_NAME => format!(
                    "the view `{}` cannot be selected from after the plan: {}",
                    Escaped(&item.name),
                    Escaped(now)
                ),
                "default" => format!(
                    "the default of `{}` cannot be evaluated after the plan: {}",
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
}

/// What [`Resolution::classified`] tells of a plan, one line for each thing.
struct Classified {
    not_compared: Vec<String>,
    broken: Vec<String>,
    unserved: Vec<String>,
}

/// A kind of write, as a phrase: `a delete from`.
fn write_phrase(kind: &str) -> &'static str {
    match kind {
        "insert" => "an insert into",
        "delete" => "a delete from",
        _ => "an update of",
    }
}

fn trigger_broken_line(table: &str, name: &str, words: &str) -> String {
    format!(
        "the trigger `{}` on `{}` does not compile after the plan: {}",
        Escaped(name),
        Escaped(table),
        Escaped(words)
    )
}

fn trigger_failing_line(table: &str, name: &str, words: &str) -> String {
    format!(
        "trigger `{}` on `{}` does not resolve: {}",
        Escaped(name),
        Escaped(table),
        Escaped(words)
    )
}

/// A line's key: the table (folded), the kind of write and **the engine's words**:
/// two columns of one table can fail for different reasons, and one line naming
/// both under the first reason tells the second wrong.
type WriteKey = (String, &'static str, String);

/// What a failing write is told by, or a failing trigger tells it by.
fn write_key(failure: &Failure) -> WriteKey {
    link_key(failure.table, failure.kind, failure.words)
}

/// The link between a write and a trigger: one key for both, so that the two
/// cannot drift. A trigger's `kind` is its event.
fn link_key(table: &str, kind: &'static str, words: &str) -> WriteKey {
    (ident::fold(table).into_owned(), kind, words.to_owned())
}

/// One line for each table, kind of write and reason among `failures`, in the
/// order each first comes: the columns an update sets, and the names of the
/// rowid it sets, are listed in the one line. The engine's words are the group's,
/// and name no trigger.
fn write_lines<'a>(failures: impl Iterator<Item = Failure<'a>>, what: &str) -> Vec<String> {
    let mut lines: Vec<(Failure<'a>, Vec<&str>)> = Vec::new();
    let mut index: BTreeMap<WriteKey, usize> = BTreeMap::new();
    for failure in failures {
        let at = *index.entry(write_key(&failure)).or_insert_with(|| {
            lines.push((failure, Vec::new()));
            lines.len() - 1
        });
        lines[at].1.extend(failure.name);
    }
    lines
        .into_iter()
        .map(|(item, names)| {
            let words = item.words;
            let setting = if names.is_empty() {
                String::new()
            } else {
                let names: Vec<String> = names
                    .iter()
                    .map(|name| format!("`{}`", Escaped(name)))
                    .collect();
                format!(" (setting {})", names.join(", "))
            };
            format!(
                "{} `{}`{setting} {what}: {}",
                write_phrase(item.kind),
                Escaped(item.table),
                Escaped(words)
            )
        })
        .collect()
}

/// One line for each view, kind of write and set of triggers among `stopped`, in
/// the order each first comes: the columns an update sets are listed in the one
/// line. It names the view, the write, the column and the trigger, and says the
/// plan changed it; the engine's own words are not quoted.
fn unserved_lines(stopped: &[(Refusal<'_>, Vec<String>)]) -> Vec<String> {
    let mut lines: Vec<(Refusal<'_>, &[String], Vec<&str>)> = Vec::new();
    let mut index: BTreeMap<(String, &'static str, &[String]), usize> = BTreeMap::new();
    for (refusal, triggers) in stopped {
        let key = (
            ident::fold(refusal.table).into_owned(),
            refusal.kind,
            &triggers[..],
        );
        let at = *index.entry(key).or_insert_with(|| {
            lines.push((*refusal, &triggers[..], Vec::new()));
            lines.len() - 1
        });
        lines[at].2.extend(refusal.name);
    }
    lines
        .into_iter()
        .map(|(refusal, triggers, names)| {
            let setting = if names.is_empty() {
                String::new()
            } else {
                let names: Vec<String> = names
                    .iter()
                    .map(|name| format!("`{}`", Escaped(name)))
                    .collect();
                format!(" (setting {})", names.join(", "))
            };
            let named: Vec<String> = triggers
                .iter()
                .map(|name| format!("`{}`", Escaped(name)))
                .collect();
            let (what, so) = match triggers {
                [_] => ("trigger", "so that it no longer fires for it"),
                _ => ("triggers", "so that they no longer fire for it"),
            };
            format!(
                "{} `{}`{setting} is refused after the plan, though the view took it before \
                 it: the plan changed the {what} {} {so}",
                write_phrase(refusal.kind),
                Escaped(refusal.table),
                named.join(", ")
            )
        })
        .collect()
}

/// How [`Resolution::failing`] words one answer; none for one that could not
/// be asked, which is a line of its own where what stands in its way is said.
fn failing_line(item: &Unresolved) -> Option<String> {
    // Not a note: the view resolves for an application, and a word that is a
    // string by intent would be told on every plan (DEC-3187.1).
    if item.what == STRING_FOR_NAME {
        return None;
    }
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
    /// What a view took before the plan and refuses as its own after it, because
    /// the plan changed a trigger so that it no longer serves the write
    /// ([`Resolution::unserved`]).
    pub unserved: Vec<String>,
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
    let after = resolution_with(database, before.asks, &DefaultsWritten::of(plan))?;
    let told = after.classified(before, &Renamed::of(plan));
    Ok(Compared {
        already: before.failing(),
        not_compared: told.not_compared,
        unserved: told.unserved,
        broken: told.broken,
    })
}

#[cfg(test)]
mod tests;
