//! The SQLite driver module (#2950): the one file that names `rusqlite`.
//!
//! ARCHITECTURE constraint 9 reads "one file per driver", and this is the third
//! one. Unlike [`crate::mssql`] and [`crate::postgres`] it is public:
//! [`crate::Conn`] has a `Sqlite` variant that runs statements and
//! transactions, and no row type for it, so the engine crate `pbps-sqlite`
//! reads through [`Connection`]'s typed functions, which it reaches with
//! [`crate::Conn::sqlite`] (DEC-2950.17). No `rusqlite` type appears in any
//! signature here.
//!
//! # Synchronous on purpose
//!
//! `rusqlite::Connection` is `Send` and not `Sync`, and SQLite runs inside the
//! calling thread: there is no server to wait for. This module is therefore
//! plain blocking code, and the async [`crate::Conn`] methods call it in
//! place: a borrowed connection cannot move to a blocking thread, and a call
//! abandoned there could outlive its caller (DEC-2950.17). A transaction lives
//! in the connection, so it spans those calls.
//!
//! # What the setup refuses, and why
//!
//! Each of these was measured on a real SQLite (#2950, the feasibility study):
//!
//! - `PRAGMA foreign_keys` is per connection, off by default in a distribution
//!   build and on in the bundled one, and **silently ignored inside a
//!   transaction**. A connection that exists here has it on, read back, and a
//!   transaction does not start unless it still reads on.
//! - A path is a path. SQLite reads `""` as a private temporary file,
//!   `":memory:"` as a private database that no second connection can reach,
//!   and a name starting with `file:` as a URI (the bundled build turns URI
//!   handling on by default). All three are refused, and
//!   [`Connection::open_in_memory`] is the one way to ask for memory.
//! - Opening a file does not read it. The setup reads the schema once, so a
//!   file that is not a database is refused where it opens and not at the first
//!   query of some later step.
//! - A write-protected file opened for writing silently becomes a read-only
//!   connection. That is refused: this module opens a database to change it.
//!
//! The one transaction that runs with foreign keys off is
//! [`ForeignKeysOff`] (DEC-2950.22).

use std::io;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use pbps_dialect::TransactionFraming;
use rusqlite::OpenFlags;
use rusqlite::hooks::{AuthAction, AuthContext, Authorization};
use rusqlite::types::{Value as DriverValue, ValueRef};

use crate::DbError;

// A rollback-journal COMMIT holds PENDING, so new readers cannot enter and
// the readers already inside the window can finish their statements. Retry
// without changing the connection's busy timeout so there is no setting to
// restore after COMMIT (DEC-3147.1).
const COMMIT_BUSY_RETRY: Duration = Duration::from_millis(100);

/// Whether opening may create the file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpenMode {
    /// The file must exist. An absent file is refused and nothing is created:
    /// a mistyped path must not turn into a new, empty database that every
    /// later command then reads as "no schema yet".
    ExistingOnly,
    /// A missing file is created, empty. The directory must exist.
    CreateIfMissing,
}

/// A SQLite library version, ordered by its first three components.
///
/// A fourth component (SQLite once shipped `3.8.11.1`) is accepted and
/// dropped: nothing in this tool is gated on it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Version {
    pub major: u32,
    pub minor: u32,
    pub patch: u32,
}

impl Version {
    #[must_use]
    pub const fn new(major: u32, minor: u32, patch: u32) -> Self {
        Self {
            major,
            minor,
            patch,
        }
    }

    /// Reads the text `sqlite_version()` answers. Anything else is refused:
    /// a version that cannot be read must not compare as old or as new.
    pub fn parse(text: &str) -> Result<Self, DbError> {
        let bad = || DbError::BadRow("sqlite_version() did not answer major.minor.patch".into());
        let parts: Vec<u32> = text
            .split('.')
            .map(|part| part.parse::<u32>().map_err(|_| bad()))
            .collect::<Result<_, _>>()?;
        match parts[..] {
            [major, minor, patch] | [major, minor, patch, _] => Ok(Self::new(major, minor, patch)),
            _ => Err(bad()),
        }
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

/// One SQLite value, the five storage classes and nothing the driver adds.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Null,
    Integer(i64),
    Real(f64),
    Text(String),
    Blob(Vec<u8>),
}

impl Value {
    fn kind(&self) -> &'static str {
        match self {
            Value::Null => "NULL",
            Value::Integer(_) => "an integer",
            Value::Real(_) => "a real",
            Value::Text(_) => "text",
            Value::Blob(_) => "a blob",
        }
    }

    fn to_driver(&self) -> DriverValue {
        match self {
            Value::Null => DriverValue::Null,
            Value::Integer(n) => DriverValue::Integer(*n),
            Value::Real(x) => DriverValue::Real(*x),
            Value::Text(s) => DriverValue::Text(s.clone()),
            Value::Blob(b) => DriverValue::Blob(b.clone()),
        }
    }

    fn from_driver(value: ValueRef<'_>) -> Result<Self, DbError> {
        Ok(match value {
            ValueRef::Null => Value::Null,
            ValueRef::Integer(n) => Value::Integer(n),
            ValueRef::Real(x) => Value::Real(x),
            // SQLite stores any bytes as text. Replacing the bad ones would
            // hand a caller a name that is not the one in the database.
            ValueRef::Text(bytes) => Value::Text(
                String::from_utf8(bytes.to_vec())
                    .map_err(|_| DbError::BadRow("a text value is not valid UTF-8".into()))?,
            ),
            ValueRef::Blob(bytes) => Value::Blob(bytes.to_vec()),
        })
    }
}

/// One result row. The accessors say whether a column was absent, NULL or of
/// another type, because a catalog reader must not read those as one answer.
#[derive(Clone, Debug, PartialEq)]
pub struct Record(Vec<Value>);

impl Record {
    #[must_use]
    pub fn len(&self) -> usize {
        self.0.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    fn column(&self, index: usize) -> Result<&Value, DbError> {
        self.0.get(index).ok_or_else(|| {
            DbError::BadRow(format!(
                "column {index} is out of range for a row of {}",
                self.0.len()
            ))
        })
    }

    pub fn text(&self, index: usize) -> Result<&str, DbError> {
        let value = self.column(index)?;
        match value {
            Value::Text(s) => Ok(s),
            Value::Null | Value::Integer(_) | Value::Real(_) | Value::Blob(_) => Err(
                DbError::BadRow(format!("column {index} is {}, expected text", value.kind())),
            ),
        }
    }

    pub fn integer(&self, index: usize) -> Result<i64, DbError> {
        let value = self.column(index)?;
        match value {
            Value::Integer(n) => Ok(*n),
            Value::Null | Value::Real(_) | Value::Text(_) | Value::Blob(_) => Err(DbError::BadRow(
                format!("column {index} is {}, expected an integer", value.kind()),
            )),
        }
    }

    /// Text, or `None` for NULL. Any other type, and a column that is not there,
    /// are errors: a nullable column is the one place NULL is an answer, and a
    /// value of another type must not read as its absence.
    pub fn optional_text(&self, index: usize) -> Result<Option<&str>, DbError> {
        match self.column(index)? {
            Value::Null => Ok(None),
            Value::Text(s) => Ok(Some(s)),
            value @ (Value::Integer(_) | Value::Real(_) | Value::Blob(_)) => Err(DbError::BadRow(
                format!("column {index} is {}, expected text or NULL", value.kind()),
            )),
        }
    }

    /// An integer, or `None` for NULL; see [`Record::optional_text`].
    pub fn optional_integer(&self, index: usize) -> Result<Option<i64>, DbError> {
        match self.column(index)? {
            Value::Null => Ok(None),
            Value::Integer(n) => Ok(Some(*n)),
            value @ (Value::Real(_) | Value::Text(_) | Value::Blob(_)) => {
                Err(DbError::BadRow(format!(
                    "column {index} is {}, expected an integer or NULL",
                    value.kind()
                )))
            }
        }
    }
}

/// One action SQLite's authorizer reported while preparing a statement.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AuthEvent {
    Select,
    Read {
        database: Option<String>,
        table: String,
        column: String,
        accessor: Option<String>,
    },
    Function {
        name: String,
    },
    Other(String),
}

/// What preparing a statement under an authorizer observed, without stepping it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreparedAudit {
    pub events: Vec<AuthEvent>,
    pub parameters: usize,
}

type ClearAuth = fn(rusqlite::hooks::AuthContext<'_>) -> rusqlite::hooks::Authorization;

struct PrepareGuard<'a> {
    conn: &'a mut rusqlite::Connection,
    active: bool,
    restore_dqs: Option<bool>,
    /// A held connection gets its own authorizer back, not none.
    held: Option<Arc<AtomicBool>>,
}

impl PrepareGuard<'_> {
    fn restore(&mut self) -> Result<(), DbError> {
        let auth = if !std::mem::take(&mut self.active) {
            Ok(())
        } else if let Some(own) = self.held.take() {
            hold(self.conn, own)
        } else {
            self.conn
                .authorizer(None::<ClearAuth>)
                .map_err(|e| driver_error(e).context("removing the SQLite authorizer"))
        };
        let dqs = self.restore_dqs.take().map_or(Ok(()), |prev| {
            self.conn
                .set_db_config(rusqlite::config::DbConfig::SQLITE_DBCONFIG_DQS_DML, prev)
                .map(|_| ())
                .map_err(|e| driver_error(e).context("restoring SQLite double-quoted string mode"))
        });
        auth?;
        dqs
    }
}

impl Drop for PrepareGuard<'_> {
    fn drop(&mut self) {
        let _ = self.restore();
    }
}

/// An open SQLite database, with foreign keys enforced.
///
/// `Send` and not `Sync`, as the library's own connection is.
pub struct Connection {
    /// `None` once the connection was closed, because the switches of a
    /// [`ForeignKeysOff`] transaction could not be confirmed restored or a
    /// guard asked for it through [`Connection::close`]. Reached
    /// only through [`Connection::inner`] and [`Connection::inner_mut`], so no
    /// call can run on a connection left in that state, or on one whose
    /// guarded transaction has ended.
    inner: Option<rusqlite::Connection>,
    /// Declared after `inner`, so the database is closed before what is
    /// parked here is dropped.
    parked: Option<Box<dyn std::any::Any + Send>>,
    /// Set while a [`ForeignKeysOff`] holds the transaction.
    held: bool,
    /// Set while the connection runs a statement of its own that a held
    /// connection's authorizer would refuse ([`Connection::own`]).
    own: Arc<AtomicBool>,
}

/// The pragmas that take an argument naming what to read, and set nothing: the
/// catalog is asked through them inside a guard's transaction, and SQLite
/// itself asks `quick_check` about a table it adds a checked column to.
const ASKED_WITH_AN_ARGUMENT: [&str; 7] = [
    "foreign_key_check",
    "foreign_key_list",
    "index_list",
    "index_xinfo",
    "quick_check",
    "table_list",
    "table_xinfo",
];

/// The one setting a held connection's SQL may change: a rebuild's rename
/// needs it, it touches no row, and every exit from the guard sets it off and
/// reads it back (DEC-2950.26).
const SET_WHILE_HELD: &str = "legacy_alter_table";

/// Whether SQL on a held connection may not do `action` (DEC-2950.22).
fn refused_while_held(action: &AuthAction<'_>) -> bool {
    // `BEGIN`, `COMMIT`, `END` and `ROLLBACK`. A savepoint is not one: none
    // ends a transaction that `BEGIN` opened, and the ledger is written under
    // one.
    matches!(action, AuthAction::Transaction { .. })
        // A value sets something, some of it while the statement is only
        // prepared. With none a pragma reads (measured), and the engine's own
        // modules ask that way.
        || matches!(
            action,
            AuthAction::Pragma {
                pragma_name,
                pragma_value: Some(_),
            } if !ASKED_WITH_AN_ARGUMENT
                .iter()
                .chain([&SET_WHILE_HELD])
                .any(|allowed| pragma_name.eq_ignore_ascii_case(allowed))
        )
}

/// Installs the authorizer a held connection carries, which SQLite asks while
/// it prepares a statement, before the statement has done anything.
fn hold(inner: &mut rusqlite::Connection, own: Arc<AtomicBool>) -> Result<(), DbError> {
    inner
        .authorizer(Some(move |context: AuthContext<'_>| {
            if !own.load(Ordering::Relaxed) && refused_while_held(&context.action) {
                Authorization::Deny
            } else {
                Authorization::Allow
            }
        }))
        .map_err(|e| driver_error(e).context("installing the SQLite authorizer"))
}

fn closed() -> DbError {
    DbError::Refused(
        "this SQLite connection was closed: it could not be confirmed restored after a \
         transaction that changed its switches or the schema text"
            .into(),
    )
}

/// A guard's transaction can end under it: by a rollback, or by a statement
/// that rolls the whole of it back. Foreign keys are still off then, and a
/// statement would be committed by itself.
fn refuse_ended(held: bool, inner: &rusqlite::Connection) -> Result<(), DbError> {
    if held && inner.is_autocommit() {
        return Err(DbError::Refused(
            "the transaction that ran with foreign keys off has already ended; nothing more runs \
             on this connection until its guard is gone"
                .into(),
        ));
    }
    Ok(())
}

impl std::fmt::Debug for Connection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Connection")
            .field("inner", &self.inner)
            .field("parked", &self.parked.is_some())
            .finish()
    }
}

impl Connection {
    /// Opens a database file read-write.
    ///
    /// Three outcomes are kept apart, because each means something else to a
    /// command: an absent file (`Connect` carrying `NotFound`, under
    /// [`OpenMode::ExistingOnly`]), an empty database (opens; its catalog is
    /// empty) and one that cannot be read (`Connect` for an I/O failure,
    /// `Driver` with code 26 for a file that is not a database, `Refused` for a
    /// write-protected one).
    ///
    /// The busy timeout is 0: a second deployer is refused at once unless the
    /// state layer sets a wait for the apply lock. A transaction that already
    /// holds the write lock can retry briefly at [`Self::commit`] (DEC-3147.1).
    pub fn open(path: &Path, mode: OpenMode) -> Result<Self, DbError> {
        let shown = path.display().to_string();
        if shown.is_empty() || shown == ":memory:" {
            return Err(DbError::BadConnectionString(
                "an empty path or `:memory:` is not a database file on disk; \
                 pass the path to a SQLite database file instead"
                    .into(),
            ));
        }
        // The bundled library is built with URI handling on by default, so a
        // name that starts with `file:` would open something other than the
        // file it names (`?mode=memory` opens a private memory database).
        if shown
            .get(..5)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("file:"))
        {
            return Err(DbError::BadConnectionString(format!(
                "`{shown}` starts with `file:`, which SQLite reads as a URI and pbps refuses; \
                 pass a plain database file path instead (prefix a relative filename that \
                 literally begins with `file:` with `./`)"
            )));
        }
        match std::fs::metadata(path) {
            Ok(meta) if meta.is_dir() => {
                return Err(DbError::BadConnectionString(format!(
                    "`{shown}` is a directory, not a database file"
                )));
            }
            Ok(_) => {}
            Err(reason)
                if reason.kind() == io::ErrorKind::NotFound
                    && mode == OpenMode::CreateIfMissing => {}
            Err(reason) => {
                return Err(DbError::Connect {
                    addr: shown,
                    reason,
                });
            }
        }
        let mut flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        if mode == OpenMode::CreateIfMissing {
            flags |= OpenFlags::SQLITE_OPEN_CREATE;
        }
        let inner = rusqlite::Connection::open_with_flags(path, flags).map_err(|e| {
            driver_error(e).context(format!("opening the SQLite database `{shown}`"))
        })?;
        Self::set_up(inner, &shown)
    }

    /// Opens a private in-memory database. Every call is a different, empty
    /// database; two connections never share one.
    pub fn open_in_memory() -> Result<Self, DbError> {
        let flags = OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_CREATE
            | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let inner = rusqlite::Connection::open_with_flags(":memory:", flags)
            .map_err(|e| driver_error(e).context("opening an in-memory SQLite database"))?;
        Self::set_up(inner, "the in-memory database")
    }

    fn set_up(inner: rusqlite::Connection, shown: &str) -> Result<Self, DbError> {
        inner
            .busy_timeout(Duration::ZERO)
            .map_err(|e| driver_error(e).context("setting the SQLite busy timeout"))?;
        if inner.is_readonly(rusqlite::MAIN_DB).map_err(|e| {
            driver_error(e).context("asking whether the SQLite database is read-only")
        })? {
            return Err(DbError::Refused(format!(
                "{shown} can only be opened read-only (the file is write-protected); \
                 pbps opens a database to change it"
            )));
        }
        enable_foreign_keys(&inner)?;
        inner
            .query_row("SELECT count(*) FROM sqlite_schema", [], |row| {
                row.get::<_, i64>(0)
            })
            .map_err(|e| {
                // The first read of a write-ahead database makes its shared
                // memory beside it, so a protected directory is met here.
                name_failure(driver_error(e), &format!("`{shown}`"))
                    .context(format!("reading the schema of {shown}"))
            })?;
        Ok(Self {
            inner: Some(inner),
            parked: None,
            held: false,
            own: Arc::default(),
        })
    }

    fn inner(&self) -> Result<&rusqlite::Connection, DbError> {
        let inner = self.inner.as_ref().ok_or_else(closed)?;
        refuse_ended(self.held, inner)?;
        Ok(inner)
    }

    fn inner_mut(&mut self) -> Result<&mut rusqlite::Connection, DbError> {
        let inner = self.inner.as_mut().ok_or_else(closed)?;
        refuse_ended(self.held, inner)?;
        Ok(inner)
    }

    /// How long a statement waits for another connection's lock before it
    /// fails with a busy error (extended code 5). Zero means not at all.
    pub fn set_busy_timeout(&self, timeout: Duration) -> Result<(), DbError> {
        self.inner()?
            .busy_timeout(timeout)
            .map_err(|e| driver_error(e).context("setting the SQLite busy timeout"))
    }

    /// Closes the connection, which rolls back whatever is open on it: for a
    /// guard that could not end its transaction.
    pub fn close(&mut self) {
        self.inner = None;
    }

    /// Whether a transaction is open on this connection.
    #[must_use]
    pub fn in_transaction(&self) -> bool {
        // A closed connection holds nothing: closing it rolled back.
        self.inner
            .as_ref()
            .is_some_and(|inner| !inner.is_autocommit())
    }

    /// The linked library's version, from `sqlite_version()`.
    pub fn version(&self) -> Result<Version, DbError> {
        let rows = self.query("SELECT sqlite_version()", &[])?;
        let row = rows
            .first()
            .ok_or_else(|| DbError::BadRow("sqlite_version() returned no row".into()))?;
        Version::parse(row.text(0)?)
    }

    /// The database's size in bytes, `page_count * page_size`.
    pub fn size(&self) -> Result<u64, DbError> {
        Ok(self.number("page_count")? * self.number("page_size")?)
    }

    fn number(&self, pragma: &str) -> Result<u64, DbError> {
        let rows = self.query(&format!("PRAGMA {pragma}"), &[])?;
        let row = rows
            .first()
            .ok_or_else(|| DbError::BadRow(format!("`PRAGMA {pragma}` returned no row")))?;
        u64::try_from(row.integer(0)?)
            .map_err(|_| DbError::BadRow(format!("`PRAGMA {pragma}` is negative")))
    }

    /// A private in-memory copy of this database's pages, schema and rows alike,
    /// for a run that must change something and leave this database as it is.
    ///
    /// **Bounded twice.** The size is read first and a database over `limit` is
    /// refused before a page is read. The file can grow between that read and the
    /// copy, so the copy's own `max_page_count` is `limit` in pages: a source that
    /// has grown past it stops the copy with a refusal, and what was copied so far
    /// is dropped, never kept as a partial copy.
    ///
    /// **One consistent snapshot.** All pages go in one step under the one read
    /// lock it takes, so a writer waits (delete mode) or commits after the
    /// snapshot (WAL) and the copy is never restarted. (The library would also
    /// restart a copy made page by page if the source changed between steps;
    /// measured to give the same copies, so nothing here relies on it, and a test
    /// cannot tell the two apart.) A source that is busy, another connection's
    /// `EXCLUSIVE` lock or **this connection's own write transaction** (measured:
    /// it is busy for as long as it lasts, and the library's own retry loop never
    /// returns), is retried every 10 ms for `wait` and then fails with the
    /// library's busy code (5), so a caller's busy test answers. It never hangs.
    ///
    /// This connection is left as it was: no setting, no transaction, and its own
    /// busy wait, which is zero while the copy is made, is put back. The
    /// copy is opened through the ordinary setup, so `foreign_keys` is on (the
    /// pragma is the connection's and is not copied).
    pub fn copy_to_memory(&self, limit: u64, wait: Duration) -> Result<Connection, DbError> {
        let deadline = std::time::Instant::now() + wait;
        // `wait` is the whole bound, and it is kept by the retries below. The
        // library's own wait would run inside each read before a retry is
        // asked, so a connection set to wait longer than `wait` would wait
        // that long instead: it is zero while the copy is made, and put back.
        let before = Duration::from_millis(self.number("busy_timeout")?);
        self.set_busy_timeout(Duration::ZERO)?;
        let copied = self.pinned(deadline, || {
            let (size, page_size) = (self.size()?, self.number("page_size")?);
            if size > limit {
                return Err(DbError::Refused(format!(
                    "the database is {size} bytes and a copy is limited to {limit}"
                )));
            }
            self.copy_pages(page_size, limit / page_size, deadline)
        });
        // A copy that was made is not kept on a connection left changed.
        let restored = self.set_busy_timeout(before);
        let copy = copied?;
        restored?;
        Ok(copy)
    }

    /// Runs `work` while this connection holds a read lock on the database, so
    /// what `work` reads first and what it copies after are one snapshot.
    ///
    /// The page bound of a copy is counted in pages of the size read before it.
    /// Without the lock another connection could `VACUUM` the file to a larger
    /// page size between the two, and the same number of pages would be many
    /// times the bytes. With it that `VACUUM` is busy until the copy is done
    /// (delete mode), or is not allowed at all (a write-ahead file keeps its
    /// page size).
    ///
    /// Inside the caller's own transaction nothing is opened or closed. Outside
    /// one, a read transaction is opened and rolled back, and the connection is
    /// left as it was. The caller has set this connection's own wait to zero, and a writer that is
    /// committing makes even the first read busy: it is retried until `deadline`.
    fn pinned<T>(
        &self,
        deadline: std::time::Instant,
        work: impl FnOnce() -> Result<T, DbError>,
    ) -> Result<T, DbError> {
        let own = !self.in_transaction();
        if own {
            self.execute_batch("BEGIN")?;
        }
        // The read that takes the lock; a `BEGIN` alone takes none.
        let done = retry_busy(
            deadline,
            || true,
            || self.query("SELECT count(*) FROM sqlite_schema", &[]),
        )
        .and_then(|_| work());
        if own {
            // A read transaction: there is nothing to undo, and a failure to end
            // it cannot replace the answer.
            let _ = self.execute_batch("ROLLBACK");
        }
        done
    }

    fn copy_pages(
        &self,
        page_size: u64,
        max_pages: u64,
        deadline: std::time::Instant,
    ) -> Result<Connection, DbError> {
        use rusqlite::backup::{Backup, StepResult};
        let mut copy = Self::open_in_memory()?;
        // The copy takes the source's page size by itself (measured, 512 to 65536),
        // and its `max_page_count` counts those pages.
        copy.execute_batch(&format!("PRAGMA max_page_count = {max_pages}"))?;
        {
            let backup = Backup::new(self.inner()?, copy.inner_mut()?).map_err(driver_error)?;
            loop {
                match backup.step(-1) {
                    Ok(StepResult::Done) => break,
                    Ok(StepResult::Busy | StepResult::Locked) => {
                        let left = deadline.saturating_duration_since(std::time::Instant::now());
                        if left.is_zero() {
                            return Err(DbError::Driver {
                                message: "database is locked: it stayed busy for the whole wait \
                                          while it was copied"
                                    .into(),
                                code: Some("5".into()),
                                diagnostic: None,
                            });
                        }
                        std::thread::sleep(left.min(Duration::from_millis(10)));
                    }
                    Ok(_) => {}
                    Err(rusqlite::Error::SqliteFailure(failure, _))
                        if failure.code == rusqlite::ErrorCode::DiskFull =>
                    {
                        return Err(DbError::Refused(format!(
                            "the database grew past {} bytes while it was copied",
                            max_pages * page_size
                        )));
                    }
                    Err(e) => return Err(driver_error(e)),
                }
            }
        }
        // The bound counted pages of `page_size`. The read lock held around this
        // makes another size impossible; were it not, the bound meant nothing.
        let copied = copy.number("page_size")?;
        if copied != page_size {
            return Err(DbError::Refused(format!(
                "the database's page size changed from {page_size} to {copied} while it was copied"
            )));
        }
        // The bound was for the copy; what a run does to the copy is its own.
        copy.execute_batch("PRAGMA max_page_count = 4294967294")?;
        Ok(copy)
    }

    /// Prepares one statement under a temporary authorizer without stepping it,
    /// disabling `DQS_DML` during prepare so mistyped quoted columns fail
    /// instead of becoming strings. Both are restored on every return path.
    pub fn prepare_authorized(
        &mut self,
        sql: &str,
        mut authorize: impl FnMut(&AuthEvent) -> Result<(), String> + Send + 'static,
    ) -> Result<PreparedAudit, DbError> {
        use rusqlite::config::DbConfig::SQLITE_DBCONFIG_DQS_DML;
        let held = self.held.then(|| Arc::clone(&self.own));
        let holding = held.is_some();
        let prev = self
            .inner()?
            .db_config(SQLITE_DBCONFIG_DQS_DML)
            .map_err(|e| driver_error(e).context("reading SQLite double-quoted string mode"))?;
        let restore_dqs = prev.then_some(prev);
        if prev {
            self.inner()?
                .set_db_config(SQLITE_DBCONFIG_DQS_DML, false)
                .map_err(|e| {
                    driver_error(e).context("disabling SQLite double-quoted string mode")
                })?;
        }
        let mut guard = PrepareGuard {
            conn: self.inner_mut()?,
            active: false,
            restore_dqs,
            held,
        };
        let state = std::sync::Arc::new(std::sync::Mutex::new((Vec::new(), None::<String>)));
        let sink = std::sync::Arc::clone(&state);
        guard
            .conn
            .authorizer(Some(move |ctx: rusqlite::hooks::AuthContext<'_>| {
                let event = if let AuthAction::Select = ctx.action {
                    AuthEvent::Select
                } else if let AuthAction::Read {
                    table_name,
                    column_name,
                } = ctx.action
                {
                    AuthEvent::Read {
                        database: ctx.database_name.map(str::to_owned),
                        table: table_name.to_owned(),
                        column: column_name.to_owned(),
                        accessor: ctx.accessor.map(str::to_owned),
                    }
                } else if let AuthAction::Function { function_name } = ctx.action {
                    AuthEvent::Function {
                        name: function_name.to_owned(),
                    }
                } else {
                    AuthEvent::Other(format!("{:?}", ctx.action))
                };
                // The one authorizer a connection has: the hold's rule goes on
                // under this one.
                let decision =
                    if holding && refused_while_held(&ctx.action) {
                        Err("refused while this connection's transaction runs with foreign keys off"
                        .to_owned())
                    } else {
                        authorize(&event)
                    };
                let mut lock = sink
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                lock.0.push(event);
                match decision {
                    Ok(()) => Authorization::Allow,
                    Err(reason) => {
                        lock.1.get_or_insert(reason);
                        Authorization::Deny
                    }
                }
            }))
            .map_err(|e| driver_error(e).context("installing the SQLite authorizer"))?;
        guard.active = true;

        let prepared = guard.conn.prepare(sql).map(|stmt| stmt.parameter_count());
        let restored = guard.restore();
        let mut lock = state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let (events, denied) = (std::mem::take(&mut lock.0), lock.1.take());
        drop(lock);
        restored?;
        if let Some(reason) = denied {
            return Err(DbError::Refused(reason));
        }
        Ok(PreparedAudit {
            events,
            parameters: prepared.map_err(driver_error)?,
        })
    }

    /// Runs one or more statements that return no rows.
    pub fn execute_batch(&self, sql: &str) -> Result<(), DbError> {
        self.inner()?.execute_batch(sql).map_err(driver_error)
    }

    /// Runs one statement with bound parameters and returns the rows it
    /// changed. A statement that returns rows is an error here; use
    /// [`Connection::query`].
    pub fn execute(&self, sql: &str, params: &[Value]) -> Result<u64, DbError> {
        let changed = self
            .inner()?
            .execute(
                sql,
                rusqlite::params_from_iter(params.iter().map(Value::to_driver)),
            )
            .map_err(driver_error)?;
        Ok(changed as u64)
    }

    /// Runs one statement with bound parameters and returns every row.
    pub fn query(&self, sql: &str, params: &[Value]) -> Result<Vec<Record>, DbError> {
        let mut statement = self.inner()?.prepare(sql).map_err(driver_error)?;
        let width = statement.column_count();
        let mut rows = statement
            .query(rusqlite::params_from_iter(
                params.iter().map(Value::to_driver),
            ))
            .map_err(driver_error)?;
        let mut out = Vec::new();
        while let Some(row) = rows.next().map_err(driver_error)? {
            let mut values = Vec::with_capacity(width);
            for index in 0..width {
                values.push(Value::from_driver(
                    row.get_ref(index).map_err(driver_error)?,
                )?);
            }
            out.push(Record(values));
        }
        Ok(out)
    }

    /// Asks a question of the connection as it is: `query_only` is on while
    /// `ask` runs, so a write it makes by mistake is refused, and it is
    /// restored on every exit or the connection is closed. That is a guard
    /// against a mistake, not a sandbox: a held connection's authorizer is what
    /// stops SQL from turning `query_only` off (DEC-2950.22), and a plain
    /// connection has none, so `ask` must be code that only reads. Foreign key
    /// enforcement is not touched: a
    /// transaction that runs with it on is asked as it runs. A transaction that
    /// runs with it off is asked through [`ForeignKeysOff::enforcing`].
    pub fn asking<T>(
        &mut self,
        ask: impl FnOnce(&Connection) -> Result<T, DbError>,
    ) -> Result<T, DbError> {
        ask_with(self, Enforcement::Untouched, ask)
    }

    /// Compiles one statement and does not run it: whether the engine accepts
    /// it, and its words where it does not.
    ///
    /// Preparing is all the engine needs to refuse a write that fires a trigger
    /// it cannot compile (measured: the same words as `EXPLAIN` of it). `EXPLAIN`
    /// compiles the same program and then returns it a row for each opcode, which
    /// grows with the columns of a table the statement rewrites, so a question
    /// asked of every column of a wide table cost the square of its width.
    pub fn prepares(&self, sql: &str) -> Result<(), DbError> {
        self.inner()?.prepare(sql).map(drop).map_err(driver_error)
    }

    /// [`Connection::prepares`] with double-quoted strings off, as
    /// [`Connection::prepare_authorized`] compiles: a quoted name that resolves
    /// to nothing is an error and not a string. It takes `&self`, since a
    /// resolution is asked of a shared borrow, and sets no authorizer, so what
    /// it compiles is not audited. The setting is put back on every return path,
    /// the error of the compile included.
    pub fn prepares_without_quoted_strings(&self, sql: &str) -> Result<(), DbError> {
        use rusqlite::config::DbConfig::SQLITE_DBCONFIG_DQS_DML;
        let inner = self.inner()?;
        let prev = inner
            .db_config(SQLITE_DBCONFIG_DQS_DML)
            .map_err(|e| driver_error(e).context("reading SQLite double-quoted string mode"))?;
        if !prev {
            return inner.prepare(sql).map(drop).map_err(driver_error);
        }
        inner
            .set_db_config(SQLITE_DBCONFIG_DQS_DML, false)
            .map_err(|e| driver_error(e).context("disabling SQLite double-quoted string mode"))?;
        let compiled = inner.prepare(sql).map(drop).map_err(driver_error);
        let restored = inner
            .set_db_config(SQLITE_DBCONFIG_DQS_DML, true)
            .map_err(|e| driver_error(e).context("restoring SQLite double-quoted string mode"));
        // A setting that cannot be put back is the louder failure.
        restored.and(compiled)
    }

    /// The bytes of the file `main` was opened from, empty for a database with
    /// none (in memory, or a temporary one).
    ///
    /// Asked of the statement `PRAGMA database_list` and not of the
    /// table-valued `pragma_database_list`: a table of that name in any schema
    /// takes the table-valued form's place, with whatever rows it holds
    /// (measured), and no object does that to the statement. The bytes are
    /// returned as stored because a file name on Unix need not be UTF-8, which
    /// [`Connection::query`] refuses in a text value.
    pub fn main_database_file(&self) -> Result<Vec<u8>, DbError> {
        let mut statement = self
            .inner()?
            .prepare("PRAGMA database_list")
            .map_err(driver_error)?;
        let mut rows = statement.query([]).map_err(driver_error)?;
        while let Some(row) = rows.next().map_err(driver_error)? {
            let name = match row.get_ref(1).map_err(driver_error)? {
                ValueRef::Text(name) => name,
                ValueRef::Null | ValueRef::Integer(_) | ValueRef::Real(_) | ValueRef::Blob(_) => {
                    return Err(DbError::BadRow("a database's name is not text".into()));
                }
            };
            if name != b"main" {
                continue;
            }
            return match row.get_ref(2).map_err(driver_error)? {
                ValueRef::Text(file) => Ok(file.to_vec()),
                ValueRef::Null => Ok(Vec::new()),
                ValueRef::Integer(_) | ValueRef::Real(_) | ValueRef::Blob(_) => Err(
                    DbError::BadRow("the database's file name is not text".into()),
                ),
            };
        }
        Err(DbError::BadRow(
            "`PRAGMA database_list` does not list `main`".into(),
        ))
    }

    /// [`name_failure`], naming the file this connection has `main` open from.
    #[must_use]
    pub fn name_failure(&self, error: DbError) -> DbError {
        let place = match self.main_database_file() {
            Ok(file) if !file.is_empty() => format!("`{}`", String::from_utf8_lossy(&file)),
            // Not knowing the name is no reason to lose the error.
            Ok(_) | Err(_) => "the database".to_owned(),
        };
        name_failure(error, &place)
    }

    /// Parks one value on this connection, to live exactly as long as it.
    ///
    /// For the engine's lock: SQLite's apply lock is an operating-system lock
    /// that lasts as long as a guard value, and the command that took it holds
    /// the connection and nothing else across its steps. This crate cannot
    /// name the guard's type, so the slot is type-erased; whoever parks a
    /// value is the only one who knows what to take out. One slot, not a map:
    /// a second value while one is parked is refused and handed back, never
    /// swapped in, because replacing a guard would release the lock it holds.
    pub fn park(
        &mut self,
        value: Box<dyn std::any::Any + Send>,
    ) -> Result<(), Box<dyn std::any::Any + Send>> {
        if self.parked.is_some() {
            return Err(value);
        }
        self.parked = Some(value);
        Ok(())
    }

    /// Takes the parked value out, leaving the slot empty. `None` when
    /// nothing is parked, which is a different answer from a value of an
    /// unexpected type: the caller downcasts what it gets.
    pub fn unpark(&mut self) -> Option<Box<dyn std::any::Any + Send>> {
        self.parked.take()
    }

    /// Opens a transaction.
    ///
    /// What the transaction statements say is the dialect's (ADR-0014 section
    /// 2), so they are a parameter. Before the begin, foreign keys are set and
    /// read back again: the pragma cannot be changed inside a transaction, so
    /// this is the last point at which it can be checked, and a caller that
    /// switched it off through [`Connection::execute_batch`] is not carried
    /// into a transaction that silently does not enforce it. A transaction
    /// already open is refused for the same reason.
    pub fn begin(&mut self, framing: &TransactionFraming) -> Result<(), DbError> {
        self.refuse_held()?;
        self.begin_with(framing, true)
    }

    /// The one way a transaction of [`Connection::begin`] or
    /// [`ForeignKeysOff`] is opened, with foreign key enforcement set as asked
    /// and read back first.
    fn begin_with(&self, framing: &TransactionFraming, foreign_keys: bool) -> Result<(), DbError> {
        self.refuse_open_transaction()?;
        let inner = self.inner()?;
        if foreign_keys {
            enable_foreign_keys(inner)?;
        } else {
            set_switch(inner, "foreign_keys", false)?;
        }
        inner
            .execute_batch(&framing.begin)
            .map_err(|e| driver_error(e).context("opening a SQLite transaction"))
    }

    fn refuse_open_transaction(&self) -> Result<(), DbError> {
        if self.in_transaction() {
            return Err(DbError::Refused(
                "a SQLite transaction is already open on this connection; \
                 foreign keys cannot be checked inside it"
                    .into(),
            ));
        }
        Ok(())
    }

    /// A commit or a begin that went around the guard would leave it reporting
    /// on a transaction that is not the one it opened. A rollback is let
    /// through: it records nothing, and the guard restores either way.
    fn refuse_held(&self) -> Result<(), DbError> {
        if self.held {
            return Err(DbError::Refused(
                "this connection's transaction runs with foreign keys off; it is ended \
                 through its guard"
                    .into(),
            ));
        }
        Ok(())
    }

    /// Runs `work`, the connection's own transaction statements, past a hold.
    fn own<T>(&self, work: impl FnOnce() -> T) -> T {
        let was = self.own.swap(true, Ordering::Relaxed);
        let done = work();
        self.own.store(was, Ordering::Relaxed);
        done
    }

    /// Puts both switches back and reads them. A connection on which that
    /// cannot be confirmed is closed, which also rolls back whatever is open:
    /// inside a transaction the foreign key pragma is ignored without an error.
    fn restore(&mut self) -> Result<(), DbError> {
        self.held = false;
        let switched = self.own(|| {
            self.inner().and_then(|inner| {
                set_switch(inner, "legacy_alter_table", false)?;
                set_switch(inner, "foreign_keys", true)
            })
        });
        let restored = switched.and_then(|()| {
            self.inner_mut()?
                .authorizer(None::<ClearAuth>)
                .map_err(|e| driver_error(e).context("removing the SQLite authorizer"))
        });
        if restored.is_err() {
            self.inner = None;
        }
        restored
    }

    /// Commits, retrying BUSY briefly while the transaction stays open. If
    /// commit fails, the transaction is rolled back here. If rollback leaves
    /// the connection inside the transaction, the error says so.
    pub fn commit(&self, framing: &TransactionFraming) -> Result<(), DbError> {
        self.refuse_held()?;
        self.commit_within(framing, COMMIT_BUSY_RETRY)
    }

    /// [`Self::commit`] with its retry window given. A test widens it, so a
    /// runner slow to schedule the test's own threads cannot close the window
    /// before the test releases the reader.
    fn commit_within(&self, framing: &TransactionFraming, window: Duration) -> Result<(), DbError> {
        self.own(|| {
            retry_busy(
                std::time::Instant::now() + window,
                || self.in_transaction(),
                || self.execute_batch(&framing.commit),
            )
            .map_err(|error| {
                self.abandon(framing, error.context("committing the SQLite transaction"))
            })
        })
    }

    /// Rolls back. A rollback that fails because the engine already ended the
    /// transaction is not an error: there is nothing left to undo, and its
    /// message must not replace the failure that led here. One that leaves
    /// the connection inside the transaction is.
    pub fn rollback(&mut self, framing: &TransactionFraming) -> Result<(), DbError> {
        match self.own(|| self.execute_batch(&framing.rollback)) {
            Err(e) if self.in_transaction() => Err(
                e.context("the rollback failed and the connection is still inside the transaction")
            ),
            Ok(()) | Err(_) => Ok(()),
        }
    }

    /// Runs `work` in a transaction: commit if it returns `Ok`, roll back and
    /// return its error if not. The closure form of [`Connection::begin`],
    /// [`Connection::commit`] and [`Connection::rollback`], with their checks.
    ///
    /// A rollback that fails because the engine already ended the transaction
    /// does not replace the error that caused it.
    pub fn transaction<T>(
        &mut self,
        framing: &TransactionFraming,
        work: impl FnOnce(&Connection) -> Result<T, DbError>,
    ) -> Result<T, DbError> {
        self.begin(framing)?;
        match work(self) {
            Ok(value) => self.commit(framing).map(|()| value),
            Err(failure) => Err(self.abandon(framing, failure)),
        }
    }

    /// Rolls back after `failure` and returns it. If the rollback leaves the
    /// connection inside the transaction, the failure says so.
    fn abandon(&self, framing: &TransactionFraming, failure: DbError) -> DbError {
        match self.execute_batch(&framing.rollback) {
            Err(_) if self.in_transaction() => failure
                .context("the rollback failed and the connection is still inside the transaction"),
            Ok(()) | Err(_) => failure,
        }
    }
}

/// A transaction with foreign key enforcement off, so that a table can be
/// dropped and made again (DEC-2950.22). Every way out of it, drop and unwinding
/// included, restores both switches or closes the connection. Nothing checks
/// foreign keys on the way out: whoever commits has checked.
#[must_use = "dropping this rolls the transaction back"]
pub struct ForeignKeysOff<'a> {
    conn: &'a mut crate::Conn,
    framing: TransactionFraming,
    ended: bool,
}

/// How a committed [`ForeignKeysOff`] transaction left its connection. Not an
/// error: the changes are in the database.
#[derive(Debug)]
#[must_use]
pub enum Committed {
    /// Both switches read back restored.
    Restored,
    /// They could not be confirmed, so the connection was closed; why.
    ConnectionClosed(DbError),
}

impl<'a> ForeignKeysOff<'a> {
    pub(crate) fn begin(
        conn: &'a mut crate::Conn,
        framing: &TransactionFraming,
    ) -> Result<Self, DbError> {
        let sqlite = sqlite_of(conn)?;
        // Before there is a guard: its drop rolls back and clears `held`, and a
        // transaction or a guard that is there already is the caller's. A
        // guard's transaction may have ended while the guard is still held.
        sqlite.refuse_held()?;
        sqlite.refuse_open_transaction()?;
        // From here every failure restores, by the guard's drop.
        let guard = Self {
            conn,
            framing: framing.clone(),
            ended: false,
        };
        let sqlite = sqlite_of(guard.conn)?;
        set_switch(sqlite.inner()?, "legacy_alter_table", false)?;
        sqlite.begin_with(framing, false)?;
        // Only now: the authorizer refuses `BEGIN`, and held with no
        // transaction open, nothing would run.
        let own = Arc::clone(&sqlite.own);
        hold(sqlite.inner_mut()?, own)?;
        sqlite.held = true;
        Ok(guard)
    }

    /// The connection, inside the transaction. SQL on it neither begins nor
    /// ends a transaction and sets no pragma but `legacy_alter_table`; and once
    /// the transaction has
    /// ended every statement on it is refused, until the guard is gone.
    pub fn conn(&mut self) -> &mut crate::Conn {
        self.conn
    }

    /// Asks the database something with foreign key enforcement on, inside
    /// this transaction, and turns it off again (DEC-2950.25).
    ///
    /// SQLite compiles some of what it refuses only with enforcement on: a
    /// write into a table whose parent is gone, and what a cascade reaches.
    /// `ask` only asks: the connection is `query_only` while it runs, and its
    /// SQL cannot set that back. With enforcement on a write would cascade, in
    /// a transaction whose statements were reviewed with it off.
    ///
    /// Enforcement and `query_only` are restored on every exit, unwinding
    /// included, or the connection is closed.
    pub fn enforcing<T>(
        &mut self,
        ask: impl FnOnce(&Connection) -> Result<T, DbError>,
    ) -> Result<T, DbError> {
        ask_with(sqlite_of(self.conn)?, Enforcement::OnWhileAsking, ask)
    }

    /// Commits as [`Connection::commit`] does, then restores. `Err` means the
    /// commit failed.
    pub fn commit(mut self) -> Result<Committed, DbError> {
        self.ended = true;
        let sqlite = sqlite_of(self.conn)?;
        let committed = sqlite.commit_within(&self.framing, COMMIT_BUSY_RETRY);
        match (committed, sqlite.restore()) {
            (Ok(()), Ok(())) => Ok(Committed::Restored),
            (Ok(()), Err(why)) => Ok(Committed::ConnectionClosed(why)),
            (Err(failure), Ok(())) => Err(failure),
            (Err(failure), Err(_)) => Err(failure.context(
                "the connection was closed as well: foreign keys could not be confirmed restored",
            )),
        }
    }

    /// Rolls back, then restores.
    pub fn rollback(mut self) -> Result<(), DbError> {
        self.undo()
    }

    fn undo(&mut self) -> Result<(), DbError> {
        self.ended = true;
        let sqlite = sqlite_of(self.conn)?;
        let rolled_back = sqlite.rollback(&self.framing);
        let restored = sqlite.restore();
        rolled_back.and(restored)
    }
}

impl Drop for ForeignKeysOff<'_> {
    fn drop(&mut self) {
        if !self.ended {
            // A failure has closed the connection or left nothing open.
            let _ = self.undo();
        }
    }
}

/// What a question does to foreign key enforcement while it is asked.
#[derive(Clone, Copy)]
enum Enforcement {
    /// Left as it is: the transaction's own setting stands.
    Untouched,
    /// On while the question runs and off again after it, as a transaction that
    /// runs with enforcement off is asked (DEC-2950.25).
    OnWhileAsking,
}

/// The one way a connection is asked a question: `query_only` on while `ask`
/// runs, so that its SQL cannot write, and restored on every exit, unwinding
/// included, as read back, or the connection is closed. Both
/// [`ForeignKeysOff::enforcing`] and [`Connection::asking`] come here, so there
/// is one guard and not two.
fn ask_with<T>(
    sqlite: &mut Connection,
    enforcement: Enforcement,
    ask: impl FnOnce(&Connection) -> Result<T, DbError>,
) -> Result<T, DbError> {
    let query_only = sqlite.own(|| {
        let inner = sqlite.inner()?;
        inner
            .query_row("PRAGMA query_only", [], |row| row.get::<_, i64>(0))
            .map_err(|e| driver_error(e).context("reading SQLite `PRAGMA query_only`"))
    })?;
    let mut asking = Asking {
        sqlite,
        query_only: query_only != 0,
        enforcement,
        done: false,
    };
    asking
        .sqlite
        .own(|| set_switch(asking.sqlite.inner()?, "query_only", true))?;
    if let Enforcement::OnWhileAsking = enforcement {
        set_enforcement(asking.sqlite.inner()?, true)?;
    }
    let answer = ask(asking.sqlite);
    match (answer, asking.end()) {
        (answer, Ok(())) => answer,
        (Ok(_), Err(why)) => Err(why),
        (Err(failure), Err(_)) => Err(failure.context(match enforcement {
            Enforcement::OnWhileAsking => {
                "the connection was closed as well: foreign keys could not be confirmed off again"
            }
            Enforcement::Untouched => {
                "the connection was closed as well: `query_only` could not be confirmed restored"
            }
        })),
    }
}

/// A question under way, see [`ask_with`].
struct Asking<'a> {
    sqlite: &'a mut Connection,
    query_only: bool,
    enforcement: Enforcement,
    done: bool,
}

impl Asking<'_> {
    /// Enforcement as it was (off, where it was turned on) and `query_only` as
    /// it was, both read back. A connection on which that cannot be confirmed is
    /// closed: the statements that follow would run under a setting nobody
    /// reviewed.
    fn end(&mut self) -> Result<(), DbError> {
        self.done = true;
        let query_only = self.query_only;
        let enforcement = self.enforcement;
        let restored = self.sqlite.own(|| {
            let inner = self.sqlite.inner()?;
            if let Enforcement::OnWhileAsking = enforcement {
                set_enforcement(inner, false)?;
            }
            set_switch(inner, "query_only", query_only)
        });
        if restored.is_err() {
            self.sqlite.inner = None;
        }
        restored
    }
}

impl Drop for Asking<'_> {
    fn drop(&mut self) {
        if !self.done {
            // A failure has closed the connection.
            let _ = self.end();
        }
    }
}

/// Switches foreign key enforcement and reads it back, by the library's own
/// setting: inside a transaction `PRAGMA foreign_keys` is ignored without an
/// error, as its documentation says, and `sqlite3_db_config` is not (measured,
/// DEC-2950.25).
fn set_enforcement(inner: &rusqlite::Connection, on: bool) -> Result<(), DbError> {
    use rusqlite::config::DbConfig::SQLITE_DBCONFIG_ENABLE_FKEY;
    inner
        .set_db_config(SQLITE_DBCONFIG_ENABLE_FKEY, on)
        .map_err(|e| driver_error(e).context("switching SQLite foreign key enforcement"))?;
    let state = inner
        .query_row("PRAGMA foreign_keys", [], |row| row.get::<_, i64>(0))
        .map_err(|e| driver_error(e).context("reading SQLite `PRAGMA foreign_keys`"))?;
    if state != i64::from(on) {
        return Err(DbError::Refused(format!(
            "SQLite `PRAGMA foreign_keys` reads {state} after enforcement was switched to {on}"
        )));
    }
    Ok(())
}

fn sqlite_of(conn: &mut crate::Conn) -> Result<&mut Connection, DbError> {
    conn.sqlite().ok_or_else(|| {
        DbError::Refused("foreign keys are turned off for a transaction on SQLite only".into())
    })
}

/// Sets one of the connection's on/off pragmas and reads it back; any other
/// answer, none included, is an error.
fn set_switch(inner: &rusqlite::Connection, pragma: &str, on: bool) -> Result<(), DbError> {
    let value = if on { "ON" } else { "OFF" };
    let state = inner
        .execute_batch(&format!("PRAGMA {pragma} = {value}"))
        .and_then(|()| inner.query_row(&format!("PRAGMA {pragma}"), [], |row| row.get::<_, i64>(0)))
        .map_err(|e| {
            driver_error(e).context(format!("setting SQLite `PRAGMA {pragma}` to {value}"))
        })?;
    if state != i64::from(on) {
        return Err(DbError::Refused(format!(
            "SQLite `PRAGMA {pragma}` reads {state} after being set to {value}"
        )));
    }
    Ok(())
}

/// Sets `PRAGMA foreign_keys` and reads it back; refuses if it reads anything
/// but on. The read-back is the point: inside a transaction the setting is
/// ignored without an error, and a build compiled without foreign keys answers
/// no row at all.
fn enable_foreign_keys(inner: &rusqlite::Connection) -> Result<(), DbError> {
    inner
        .execute_batch("PRAGMA foreign_keys = ON")
        .map_err(|e| driver_error(e).context("turning on SQLite foreign key enforcement"))?;
    let state = match inner.query_row("PRAGMA foreign_keys", [], |row| row.get::<_, i64>(0)) {
        Ok(state) => Some(state),
        Err(rusqlite::Error::QueryReturnedNoRows) => None,
        Err(e) => {
            return Err(driver_error(e).context("reading back SQLite foreign key enforcement"));
        }
    };
    match state {
        Some(1) => Ok(()),
        Some(_) | None => Err(DbError::Refused(format!(
            "SQLite foreign key enforcement is off on this connection (`PRAGMA foreign_keys` reads {}); \
             pbps refuses to run without it",
            state.map_or_else(|| "nothing".to_string(), |n| n.to_string())
        ))),
    }
}

/// Runs `attempt` again, every 10 ms, while it fails busy, `can_retry` permits
/// another attempt and `deadline` is ahead; a busy failure at the deadline is
/// the answer. Any other failure, or one `can_retry` refuses, is at once.
fn retry_busy<T>(
    deadline: std::time::Instant,
    can_retry: impl Fn() -> bool,
    mut attempt: impl FnMut() -> Result<T, DbError>,
) -> Result<T, DbError> {
    loop {
        match attempt() {
            Err(error)
                if error
                    .server_error_code()
                    .and_then(|code| code.parse::<u32>().ok())
                    .is_some_and(|code| code & 0xff == 5)
                    && can_retry() =>
            {
                let left = deadline.saturating_duration_since(std::time::Instant::now());
                if left.is_zero() {
                    return Err(error);
                }
                std::thread::sleep(left.min(Duration::from_millis(10)));
            }
            other => return other,
        }
    }
}

/// A failure the library reported. The code is the extended result code as
/// decimal text (5 busy, 26 not a database, 787 foreign key), which is what
/// SQLite documents; a name would hide the number a person looks up.
/// The extended codes whose cause SQLite's own source states: a new journal
/// that could not be made because its directory is not writable
/// (`SQLITE_READONLY_DIRECTORY`), and a database file that is no longer where
/// it was opened (`SQLITE_READONLY_DBMOVED`, rollback journal modes only).
const READONLY_DIRECTORY: &str = "1544";
const DBMOVED: &str = "1032";

/// SQLite's error about the database at `place`, with a cause named only where
/// the extended code states it (SPEC §7.5, DEC-3502.6). Every code keeps the
/// engine's error underneath, so its code stays readable without parsing a
/// message, under a frame that says the code and the place: what `attempt to
/// write a readonly database` or an I/O error came from is not known here for
/// any other code. That frame goes directly over the engine's error, so that an
/// explanation already given, a busy database's among them, stays first. An
/// error with no code is this tool's own and is left alone.
#[must_use]
pub fn name_failure(error: DbError, place: &str) -> DbError {
    if let DbError::Context { message, source } = error {
        return name_failure(*source, place).context(message);
    }
    let Some(code) = error.server_error_code() else {
        return error;
    };
    let frame = match code.as_str() {
        READONLY_DIRECTORY => format!(
            "SQLite can open {place} but cannot write it (code {code}): the directory that \
             holds the file is write-protected, so the journal beside it cannot be made"
        ),
        DBMOVED => format!(
            "SQLite cannot write {place} (code {code}): the database file was moved or replaced \
             after it was opened; check the path and run again"
        ),
        _ => format!("SQLite reported code {code} on {place}"),
    };
    error.context(frame)
}

fn driver_error(error: rusqlite::Error) -> DbError {
    let code = if let rusqlite::Error::SqlInputError { error, .. } = &error {
        Some(error.extended_code.to_string())
    } else {
        error
            .sqlite_extended_error_code()
            .map(|code| code.to_string())
    };
    DbError::Driver {
        code,
        message: error.to_string(),
        diagnostic: None,
    }
}

#[cfg(test)]
mod copy_tests;
#[cfg(test)]
mod foreign_keys_off_tests;

#[cfg(test)]
mod tests {
    use std::borrow::Cow;
    use std::time::Instant;

    use super::*;

    const IMMEDIATE: TransactionFraming = TransactionFraming {
        begin: Cow::Borrowed("BEGIN IMMEDIATE"),
        commit: Cow::Borrowed("COMMIT"),
        rollback: Cow::Borrowed("ROLLBACK"),
    };

    /// A directory of this test's own, removed when it goes out of scope.
    struct TempDir(std::path::PathBuf);

    impl TempDir {
        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn dir() -> TempDir {
        let path =
            std::env::temp_dir().join(format!("pbps-sqlite-{:032x}", rand::random::<u128>()));
        std::fs::create_dir(&path).expect("a temporary directory");
        TempDir(path)
    }

    fn count(c: &Connection, sql: &str) -> i64 {
        c.query(sql, &[]).expect("query")[0]
            .integer(0)
            .expect("integer")
    }

    /// Every frame of the chain, as a chain renderer joins them.
    fn chain(error: &dyn std::error::Error) -> String {
        let mut text = error.to_string();
        let mut next = error.source();
        while let Some(frame) = next {
            text.push_str(": ");
            text.push_str(&frame.to_string());
            next = frame.source();
        }
        text
    }

    #[test]
    fn a_missing_file_without_create_is_refused_and_not_created() {
        let dir = dir();
        let path = dir.path().join("absent.db");
        match Connection::open(&path, OpenMode::ExistingOnly) {
            Err(DbError::Connect { reason, .. }) => {
                assert_eq!(reason.kind(), io::ErrorKind::NotFound);
            }
            other => panic!("expected an absent-file refusal, got {other:?}"),
        }
        assert!(!path.exists(), "a refused open must not create the file");
    }

    #[test]
    fn create_if_missing_creates_the_file_and_an_existing_open_finds_it() {
        let dir = dir();
        let path = dir.path().join("new.db");
        Connection::open(&path, OpenMode::CreateIfMissing)
            .expect("create")
            .execute_batch("CREATE TABLE t (a)")
            .expect("ddl");
        assert!(path.exists());
        let again = Connection::open(&path, OpenMode::ExistingOnly).expect("reopen");
        assert_eq!(count(&again, "SELECT count(*) FROM sqlite_schema"), 1);
    }

    #[test]
    fn an_empty_file_is_an_empty_database_not_an_error() {
        let dir = dir();
        let path = dir.path().join("empty.db");
        std::fs::write(&path, b"").expect("write");
        let c = Connection::open(&path, OpenMode::ExistingOnly).expect("open");
        assert_eq!(count(&c, "SELECT count(*) FROM sqlite_schema"), 0);
    }

    #[test]
    fn a_file_that_is_not_a_database_is_refused_where_it_opens() {
        let dir = dir();
        let path = dir.path().join("text.db");
        std::fs::write(
            &path,
            b"this is not a SQLite database, only text of some length\n".repeat(20),
        )
        .expect("write");
        let error = Connection::open(&path, OpenMode::ExistingOnly).expect_err("must refuse");
        assert_eq!(error.server_error_code().as_deref(), Some("26"));
        assert!(
            chain(&error).contains("reading the schema"),
            "{}",
            chain(&error)
        );
    }

    /// A write-ahead database makes its shared memory beside it before the
    /// first read, so a protected directory is met at the open (DEC-3502.6).
    #[cfg(unix)]
    #[test]
    fn a_write_ahead_database_in_a_write_protected_directory_is_named_at_the_open() {
        use std::os::unix::fs::PermissionsExt;
        let dir = dir();
        let path = dir.path().join("wal.db");
        {
            let c = Connection::open(&path, OpenMode::CreateIfMissing).expect("create");
            let rows = c.query("PRAGMA journal_mode = WAL", &[]).expect("wal");
            assert_eq!(rows[0].text(0).expect("mode"), "wal");
            c.execute_batch("CREATE TABLE app(a)").expect("a table");
        }
        let set = |mode| {
            std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(mode))
                .expect("chmod");
        };
        set(0o555);
        if std::fs::File::create(dir.path().join("probe")).is_ok() {
            set(0o755);
            eprintln!("skipped: this process ignores directory permissions");
            return;
        }
        let opened = Connection::open(&path, OpenMode::ExistingOnly);
        set(0o755);
        let error = opened.expect_err("the shared memory cannot be made");
        assert_eq!(error.server_error_code().as_deref(), Some("1544"));
        let text = chain(&error);
        assert!(text.contains("write-protected"), "{text}");
        assert!(text.contains("(code 1544)"), "{text}");
        assert!(text.contains("wal.db"), "{text}");
        assert!(text.contains("reading the schema"), "{text}");
        // Negative: writable again, the same file opens.
        Connection::open(&path, OpenMode::ExistingOnly).expect("opens");
    }

    #[test]
    fn only_a_code_that_states_its_cause_is_reworded() {
        let driver = |code: Option<&str>| DbError::Driver {
            code: code.map(str::to_owned),
            message: "the engine's words".into(),
            diagnostic: None,
        };
        for (code, cause) in [("1544", "write-protected"), ("1032", "moved or replaced")] {
            let named = name_failure(driver(Some(code)), "`app.db`");
            // The code is read from the error, not from the sentence.
            assert_eq!(named.server_error_code().as_deref(), Some(code));
            let message = chain(&named);
            for part in [cause, "`app.db`", &format!("(code {code})")] {
                assert!(message.contains(part), "{code}: {message}");
            }
            assert!(message.ends_with(": the engine's words"), "{message}");
        }
        // Negative: every other code, the other read-only ones included, keeps
        // the engine's words and code, and gains only the code and the place.
        for code in ["8", "264", "520", "10", "2570", "5", "26"] {
            let kept = name_failure(driver(Some(code)), "`app.db`");
            assert_eq!(kept.server_error_code().as_deref(), Some(code));
            assert_eq!(
                chain(&kept),
                format!("SQLite reported code {code} on `app.db`: the engine's words")
            );
        }
        // An explanation already given stays first.
        let explained = name_failure(driver(Some("5")).context("busy"), "`app.db`");
        assert_eq!(
            chain(&explained),
            "busy: SQLite reported code 5 on `app.db`: the engine's words"
        );
        // Negative: an error with no code is not SQLite's to annotate.
        let own = name_failure(driver(None), "`app.db`");
        assert_eq!(chain(&own), "the engine's words");
    }

    #[test]
    fn a_write_protected_file_is_refused_not_opened_read_only() {
        let dir = dir();
        let path = dir.path().join("locked.db");
        Connection::open(&path, OpenMode::CreateIfMissing).expect("create");
        let mut permissions = std::fs::metadata(&path).expect("meta").permissions();
        permissions.set_readonly(true);
        std::fs::set_permissions(&path, permissions).expect("chmod");
        if std::fs::OpenOptions::new().write(true).open(&path).is_ok() {
            eprintln!("skipped: this process can write to a write-protected file (root?)");
            return;
        }
        match Connection::open(&path, OpenMode::ExistingOnly) {
            Err(DbError::Refused(message)) => assert!(message.contains("read-only"), "{message}"),
            other => panic!("expected a refusal of the write-protected file, got {other:?}"),
        }
        // Windows will not delete a read-only file.
        let mut permissions = std::fs::metadata(&path).expect("meta").permissions();
        #[allow(clippy::permissions_set_readonly_false)]
        permissions.set_readonly(false);
        std::fs::set_permissions(&path, permissions).expect("restore");
    }

    #[test]
    fn paths_with_a_special_meaning_to_sqlite_are_not_taken_as_paths() {
        for text in ["", ":memory:"] {
            let error = Connection::open(Path::new(text), OpenMode::CreateIfMissing)
                .expect_err("must refuse");
            let DbError::BadConnectionString(message) = error else {
                panic!("expected BadConnectionString for {text:?}, got {error:?}");
            };
            assert!(
                message.contains("not a database file") && message.contains("pass the path"),
                "{text:?}: {message}"
            );
            assert!(
                !message.contains("open_in_memory"),
                "CLI refusal must not name an internal Rust function: {message}"
            );
        }
        let dir = dir();
        let error = Connection::open(dir.path(), OpenMode::ExistingOnly).expect_err("a directory");
        assert!(
            matches!(error, DbError::BadConnectionString(_)),
            "{error:?}"
        );
        // With URI handling on, this would open a private memory database and
        // succeed; it is refused before SQLite sees it, and nothing is created.
        for uri in [
            "file:pbps_uri_probe?mode=memory",
            "file:/abs/path.db",
            "FILE:/abs/upper.db",
        ] {
            let error = Connection::open(Path::new(uri), OpenMode::ExistingOnly)
                .expect_err("a file: path must not be read as a URI");
            let DbError::BadConnectionString(message) = error else {
                panic!("expected BadConnectionString for {uri:?}, got {error:?}");
            };
            assert!(
                message.contains("starts with `file:`")
                    && message.contains("plain database file path"),
                "{uri:?}: {message}"
            );
            assert!(
                !message.contains(&format!("./{uri}")),
                "must never suggest ./file:/abs/path: {message}"
            );
        }
        // Negative: a real file whose relative name starts with `./file:` opens cleanly.
        let literal = dir.path().join("file:literal.db");
        let opened = Connection::open(&literal, OpenMode::CreateIfMissing);
        assert!(opened.is_ok(), "{opened:?}");
    }

    #[test]
    fn foreign_keys_are_on_after_open_and_enforced() {
        let c = Connection::open_in_memory().expect("open");
        assert_eq!(count(&c, "PRAGMA foreign_keys"), 1);
        c.execute_batch(
            "CREATE TABLE parent (id INTEGER PRIMARY KEY);
             CREATE TABLE child (p INTEGER REFERENCES parent (id));
             INSERT INTO parent VALUES (1);
             INSERT INTO child VALUES (1);",
        )
        .expect("valid rows");
        let error = c
            .execute_batch("INSERT INTO child VALUES (2)")
            .expect_err("violation");
        assert_eq!(error.server_error_code().as_deref(), Some("787"));
    }

    #[test]
    fn the_setup_refuses_when_the_pragma_reads_off() {
        // The measured silent no-op: inside a transaction `PRAGMA foreign_keys = ON`
        // is ignored without an error, so a connection that had it off reads 0.
        let raw = rusqlite::Connection::open_in_memory().expect("raw");
        raw.execute_batch("PRAGMA foreign_keys = OFF; BEGIN")
            .expect("setup");
        match enable_foreign_keys(&raw) {
            Err(DbError::Refused(message)) => assert!(message.contains("reads 0"), "{message}"),
            other => panic!("expected a refusal, got {other:?}"),
        }
        // Control: outside a transaction the same function succeeds.
        raw.execute_batch("ROLLBACK").expect("rollback");
        enable_foreign_keys(&raw).expect("on outside a transaction");
    }

    #[test]
    fn a_transaction_turns_foreign_keys_back_on_and_refuses_to_nest() {
        let mut c = Connection::open_in_memory().expect("open");
        c.execute_batch("PRAGMA foreign_keys = OFF").expect("off");
        assert_eq!(count(&c, "PRAGMA foreign_keys"), 0);
        c.transaction(&IMMEDIATE, |tx| {
            assert_eq!(count(tx, "PRAGMA foreign_keys"), 1);
            Ok(())
        })
        .expect("transaction");

        c.execute_batch("BEGIN").expect("manual begin");
        match c.transaction(&IMMEDIATE, |_| Ok(())) {
            Err(DbError::Refused(message)) => {
                assert!(message.contains("already open"), "{message}")
            }
            other => panic!("expected a refusal to nest, got {other:?}"),
        }
        assert!(
            c.in_transaction(),
            "the refused call must leave the caller's transaction alone"
        );
    }

    #[test]
    fn ddl_rolls_back_with_its_transaction_and_persists_on_commit() {
        let mut c = Connection::open_in_memory().expect("open");
        let failure = c.transaction(&IMMEDIATE, |tx| {
            tx.execute_batch("CREATE TABLE gone (a)")?;
            tx.execute_batch("CREATE TABLE gone (a)")
        });
        assert!(failure.is_err());
        assert!(!c.in_transaction());
        assert_eq!(
            count(&c, "SELECT count(*) FROM sqlite_schema WHERE name = 'gone'"),
            0
        );

        c.transaction(&IMMEDIATE, |tx| tx.execute_batch("CREATE TABLE kept (a)"))
            .expect("commit");
        assert_eq!(
            count(&c, "SELECT count(*) FROM sqlite_schema WHERE name = 'kept'"),
            1
        );
    }

    #[test]
    fn a_failed_rollback_does_not_replace_the_error_that_caused_it() {
        let mut c = Connection::open_in_memory().expect("open");
        let error = c
            .transaction(&IMMEDIATE, |tx| -> Result<(), DbError> {
                // The engine's own end of the transaction, so the later
                // ROLLBACK fails with "no transaction is active".
                tx.execute_batch("ROLLBACK")?;
                Err(DbError::Refused("the real failure".into()))
            })
            .expect_err("must fail");
        assert!(
            matches!(&error, DbError::Refused(m) if m == "the real failure"),
            "{error:?}"
        );
        assert!(!c.in_transaction());
    }

    #[test]
    fn the_version_is_read_from_the_library_and_malformed_text_is_refused() {
        let c = Connection::open_in_memory().expect("open");
        let version = c.version().expect("version");
        eprintln!("bundled SQLite version seen by the test: {version}");
        assert!(
            version >= Version::new(3, 35, 0),
            "SQLite {version} is below 3.35.0"
        );
        assert_eq!(
            Version::parse("3.54.1").expect("parse"),
            Version::new(3, 54, 1)
        );
        assert_eq!(
            Version::parse("3.8.11.1").expect("parse"),
            Version::new(3, 8, 11)
        );
        for bad in ["", "3", "3.54", "3.x.1", "3.54.1.2.3", "v3.54.1"] {
            assert!(Version::parse(bad).is_err(), "{bad:?} must be refused");
        }
        assert!(
            Version::new(3, 9, 0) < Version::new(3, 10, 0),
            "compared as numbers, not text"
        );
    }

    #[test]
    fn two_connections_to_one_file_see_each_others_commits_and_refuse_a_second_writer() {
        let dir = dir();
        let path = dir.path().join("shared.db");
        let mut first = Connection::open(&path, OpenMode::CreateIfMissing).expect("first");
        let mut second = Connection::open(&path, OpenMode::ExistingOnly).expect("second");
        assert_eq!(
            count(&second, "PRAGMA busy_timeout"),
            0,
            "the library's 5 s default is overridden"
        );

        first
            .transaction(&IMMEDIATE, |tx| {
                tx.execute_batch("CREATE TABLE t (a)")?;
                // The reader sees the catalog as it was.
                assert_eq!(count(&second, "SELECT count(*) FROM sqlite_schema"), 0);
                // A second writer is refused at once with `database is locked`.
                let busy = second
                    .transaction(&IMMEDIATE, |_| Ok(()))
                    .expect_err("busy");
                assert_eq!(busy.server_error_code().as_deref(), Some("5"), "{busy:?}");
                // With a timeout it waits, then fails the same way.
                second.set_busy_timeout(Duration::from_millis(300))?;
                let started = Instant::now();
                let busy = second
                    .transaction(&IMMEDIATE, |_| Ok(()))
                    .expect_err("busy");
                assert_eq!(busy.server_error_code().as_deref(), Some("5"), "{busy:?}");
                assert!(
                    started.elapsed() >= Duration::from_millis(200),
                    "{:?}",
                    started.elapsed()
                );
                Ok(())
            })
            .expect("first transaction");
        assert_eq!(count(&second, "SELECT count(*) FROM sqlite_schema"), 1);
    }

    fn writer_with_a_rollback_journal_reader() -> (TempDir, Connection, Connection) {
        let dir = dir();
        let path = dir.path().join("shared.db");
        let mut writer = Connection::open(&path, OpenMode::CreateIfMissing).expect("writer");
        let mode = writer
            .query("PRAGMA journal_mode = DELETE", &[])
            .expect("journal");
        assert_eq!(mode[0].text(0).expect("mode"), "delete");
        assert_eq!(count(&writer, "PRAGMA busy_timeout"), 0);
        writer
            .execute_batch("CREATE TABLE existing (x)")
            .expect("made");
        let reader = Connection::open(&path, OpenMode::ExistingOnly).expect("reader");
        reader
            .execute_batch("BEGIN; SELECT * FROM existing")
            .expect("read transaction holds SHARED");
        writer.begin(&IMMEDIATE).expect("write transaction");
        writer
            .execute_batch("CREATE TABLE added (x); INSERT INTO existing VALUES (1)")
            .expect("changes inside the transaction");
        (dir, writer, reader)
    }

    #[test]
    fn a_busy_commit_keeps_its_changes_when_the_reader_leaves() {
        let (dir, writer, reader) = writer_with_a_rollback_journal_reader();
        let probe =
            Connection::open(&dir.path().join("shared.db"), OpenMode::ExistingOnly).expect("probe");
        assert_eq!(count(&probe, "PRAGMA busy_timeout"), 0);
        assert_eq!(count(&probe, "SELECT count(*) FROM existing"), 0);

        // A window far past the probe's deadline: the release below is then
        // in time however late the runner schedules this thread.
        let committing = std::thread::spawn(move || {
            let result = writer.commit_within(&IMMEDIATE, Duration::from_secs(30));
            (writer, result)
        });
        // RESERVED allows reads. The first refused read observes the writer
        // holding PENDING while the original reader still prevents EXCLUSIVE.
        let deadline = Instant::now() + Duration::from_secs(5);
        let pending = loop {
            match probe.query("SELECT count(*) FROM existing", &[]) {
                Ok(_) if committing.is_finished() || Instant::now() >= deadline => break false,
                Ok(_) => std::thread::yield_now(),
                Err(error) => {
                    assert_eq!(error.server_error_code().as_deref(), Some("5"), "{error:?}");
                    break true;
                }
            }
        };
        reader.execute_batch("ROLLBACK").expect("reader leaves");
        let (writer, result) = committing.join().expect("writer finished");
        result.expect("commit after the reader left");
        assert!(
            pending,
            "new readers were refused before releasing the original reader"
        );
        assert!(!writer.in_transaction());
        assert_eq!(count(&writer, "PRAGMA busy_timeout"), 0);
        assert_eq!(count(&probe, "SELECT count(*) FROM added"), 0);
        assert_eq!(count(&probe, "SELECT x FROM existing"), 1);
    }

    #[test]
    fn a_commit_with_a_reader_that_stays_waits_then_rolls_back() {
        let (_dir, writer, reader) = writer_with_a_rollback_journal_reader();
        let started = Instant::now();
        let failure = writer
            .commit(&IMMEDIATE)
            .expect_err("reader still holds SHARED");
        assert_eq!(failure.server_error_code().as_deref(), Some("5"));
        let elapsed = started.elapsed();
        assert!(elapsed >= Duration::from_millis(100), "waited {elapsed:?}");
        assert!(reader.in_transaction());
        assert!(!writer.in_transaction());
        assert_eq!(count(&writer, "PRAGMA busy_timeout"), 0);
        assert_eq!(
            count(
                &writer,
                "SELECT count(*) FROM sqlite_schema WHERE name = 'added'"
            ),
            0
        );
        assert_eq!(count(&writer, "SELECT count(*) FROM existing"), 0);
    }

    #[test]
    fn a_deferred_foreign_key_commit_failure_rolls_back_without_retry() {
        use rusqlite::hooks::{AuthAction, AuthContext, Authorization};
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };

        let mut writer = Connection::open_in_memory().expect("writer");
        writer
            .execute_batch(
                "CREATE TABLE parent (id PRIMARY KEY); \
             CREATE TABLE child (id REFERENCES parent(id) DEFERRABLE INITIALLY DEFERRED)",
            )
            .expect("schema");
        writer.begin(&IMMEDIATE).expect("write transaction");
        writer
            .execute_batch("INSERT INTO child VALUES (1)")
            .expect("deferred violation");

        // Count the prepared transaction statements to check the retry policy
        // independently of how long the test thread takes to run.
        let statements = Arc::new(AtomicUsize::new(0));
        let observed = Arc::clone(&statements);
        writer
            .inner_mut()
            .expect("open")
            .authorizer(Some(move |context: AuthContext<'_>| {
                if matches!(context.action, AuthAction::Transaction { .. }) {
                    observed.fetch_add(1, Ordering::Relaxed);
                }
                Authorization::Allow
            }))
            .expect("observe transaction statements");
        let failure = writer.commit(&IMMEDIATE).expect_err("deferred foreign key");
        assert_eq!(failure.server_error_code().as_deref(), Some("787"));
        assert_eq!(
            statements.load(Ordering::Relaxed),
            2,
            "one COMMIT and one ROLLBACK"
        );
        assert!(!writer.in_transaction());
        assert_eq!(count(&writer, "SELECT count(*) FROM child"), 0);
    }

    #[test]
    fn values_round_trip_through_parameters_and_columns_say_what_they_are() {
        let c = Connection::open_in_memory().expect("open");
        c.execute_batch("CREATE TABLE v (i, r, t, b, n)")
            .expect("ddl");
        let changed = c
            .execute(
                "INSERT INTO v VALUES (?1, ?2, ?3, ?4, ?5)",
                &[
                    Value::Integer(-7),
                    Value::Real(1.5),
                    Value::Text("naïve".into()),
                    Value::Blob(vec![0, 255]),
                    Value::Null,
                ],
            )
            .expect("insert");
        assert_eq!(changed, 1);
        let rows = c.query("SELECT i, r, t, b, n FROM v", &[]).expect("select");
        let row = &rows[0];
        assert_eq!(row.len(), 5);
        assert_eq!(row.integer(0).expect("i"), -7);
        assert_eq!(row.text(2).expect("t"), "naïve");
        // Negative cases: NULL, another type and a missing column are three errors.
        for (result, wanted) in [
            (row.text(4).map(drop), "NULL"),
            (row.integer(2).map(drop), "text"),
            (row.text(9).map(drop), "out of range"),
        ] {
            match result {
                Err(DbError::BadRow(message)) => assert!(message.contains(wanted), "{message}"),
                other => panic!("expected a row-shape error mentioning {wanted}, got {other:?}"),
            }
        }
        assert!(
            c.execute("SELECT 1", &[]).is_err(),
            "a statement that returns rows is not an execute"
        );
        // SQLite keeps any bytes as text; they are refused, not repaired.
        match c.query("SELECT CAST(x'ff' AS TEXT)", &[]) {
            Err(DbError::BadRow(message)) => assert!(message.contains("UTF-8"), "{message}"),
            other => panic!("expected a refusal of text that is not UTF-8, got {other:?}"),
        }
    }

    #[test]
    fn optional_columns_read_null_as_absent_and_nothing_else_as_absent() {
        let c = Connection::open_in_memory().expect("open");
        let rows = c
            .query("SELECT NULL, 'a', 7, 1.5, x'00', '' ", &[])
            .expect("select");
        let row = &rows[0];
        assert_eq!(row.optional_text(0).expect("null"), None);
        assert_eq!(row.optional_text(1).expect("text"), Some("a"));
        assert_eq!(
            row.optional_text(5).expect("empty"),
            Some(""),
            "empty is not NULL"
        );
        assert_eq!(row.optional_integer(0).expect("null"), None);
        assert_eq!(row.optional_integer(2).expect("integer"), Some(7));
        // Negative cases: another type and an absent column are errors, never `None`.
        for (result, wanted) in [
            (row.optional_text(2).map(drop), "an integer"),
            (row.optional_text(3).map(drop), "a real"),
            (row.optional_text(4).map(drop), "a blob"),
            (row.optional_integer(1).map(drop), "text"),
            (row.optional_integer(3).map(drop), "a real"),
            (row.optional_text(9).map(drop), "out of range"),
            (row.optional_integer(9).map(drop), "out of range"),
        ] {
            match result {
                Err(DbError::BadRow(message)) => assert!(message.contains(wanted), "{message}"),
                other => panic!("expected a row-shape error mentioning {wanted}, got {other:?}"),
            }
        }
    }

    #[test]
    fn a_connection_can_move_to_another_thread() {
        fn assert_send<T: Send>() {}
        assert_send::<Connection>();
        let c = Connection::open_in_memory().expect("open");
        let n = std::thread::spawn(move || count(&c, "SELECT 41 + 1"))
            .join()
            .expect("join");
        assert_eq!(n, 42);
    }

    #[test]
    fn prepares_compiles_a_statement_runs_nothing_and_says_what_the_engine_says() {
        let dir = dir();
        let path = dir.path().join("prepares.db");
        let c = Connection::open(&path, OpenMode::CreateIfMissing).expect("open");
        c.execute_batch(
            "CREATE TABLE t(a, b);
             CREATE TRIGGER g AFTER UPDATE OF a ON t BEGIN INSERT INTO gone VALUES (1); END;",
        )
        .expect("setup");
        // A statement that compiles is accepted and changes nothing.
        let rows = |c: &Connection| {
            let rows = c.query("SELECT count(*) FROM t", &[]).expect("count");
            rows[0].integer(0).expect("n")
        };
        c.prepares("INSERT INTO main.t DEFAULT VALUES")
            .expect("compiles");
        assert_eq!(rows(&c), 0, "an insert that compiled made no row");
        c.execute_batch("INSERT INTO t VALUES (1, 2)")
            .expect("a row");
        c.prepares("DELETE FROM main.t").expect("compiles");
        assert_eq!(rows(&c), 1, "a delete that compiled took no row");
        // The engine's words, for a table that is not there and for a trigger the
        // statement fires and cannot compile (the same words `EXPLAIN` gives).
        let missing = c.prepares("DELETE FROM main.nowhere").expect_err("refused");
        assert!(missing.to_string().contains("no such table"), "{missing}");
        let fired = c
            .prepares("UPDATE main.t SET a = a")
            .expect_err("the trigger does not compile");
        let explained = c
            .query("EXPLAIN UPDATE main.t SET a = a", &[])
            .expect_err("the same");
        assert_eq!(fired.to_string(), explained.to_string());
        // Negative: a write that fires no broken trigger compiles.
        c.prepares("UPDATE main.t SET b = b").expect("compiles");
    }

    #[test]
    fn prepares_without_quoted_strings_refuses_a_quoted_name_that_is_nothing_and_restores_the_setting()
     {
        use rusqlite::config::DbConfig::SQLITE_DBCONFIG_DQS_DML;
        let dir = dir();
        let c =
            Connection::open(&dir.path().join("q.db"), OpenMode::CreateIfMissing).expect("open");
        c.execute_batch("CREATE TABLE t(a)").expect("setup");
        let setting = |c: &Connection| c.inner().expect("open").db_config(SQLITE_DBCONFIG_DQS_DML);
        assert_eq!(setting(&c), Ok(true));
        // The ordinary compile reads the word as a string.
        c.prepares("SELECT \"b\" FROM t").expect("a string");
        let refused = c
            .prepares_without_quoted_strings("SELECT \"b\" FROM t")
            .expect_err("no such column");
        assert!(refused.to_string().contains("no such column"), "{refused}");
        // The setting is as it was after the refusal, and after a compile that passes.
        assert_eq!(setting(&c), Ok(true));
        c.prepares_without_quoted_strings("SELECT \"a\" FROM t")
            .expect("a column");
        assert_eq!(setting(&c), Ok(true));
        c.prepares("SELECT \"b\" FROM t").expect("still a string");
        // Negative: a connection that had the setting off is left off.
        c.inner()
            .expect("open")
            .set_db_config(SQLITE_DBCONFIG_DQS_DML, false)
            .expect("off");
        c.prepares_without_quoted_strings("SELECT a FROM t")
            .expect("compiles");
        assert_eq!(setting(&c), Ok(false));
    }

    #[test]
    fn prepare_authorized_reports_events_and_parameters_without_reading_rows() {
        let dir = dir();
        let path = dir.path().join("auth.db");
        let mut c = Connection::open(&path, OpenMode::CreateIfMissing).expect("open");
        c.execute_batch(
            "CREATE TABLE MixedTbl (ColA INTEGER, txt TEXT);
             CREATE TABLE other (x INTEGER);
             INSERT INTO MixedTbl VALUES (1, 'not-valid-json');",
        )
        .expect("setup");

        // Column reads carry the stored catalog spelling and parameter count is exact.
        let audit = c
            .prepare_authorized(
                "SELECT CASE WHEN (cola = ?1 AND txt LIKE 'a%') THEN 0 ELSE 1 END FROM main.\"mixedtbl\"",
                |_| Ok(()),
            )
            .expect("prepare");
        assert_eq!(audit.parameters, 1);
        assert!(audit.events.contains(&AuthEvent::Select));
        assert!(audit.events.contains(&AuthEvent::Function {
            name: "like".into(),
        }));
        assert!(audit.events.contains(&AuthEvent::Read {
            database: Some("main".into()),
            table: "MixedTbl".into(),
            column: "ColA".into(),
            accessor: None,
        }));
        assert!(audit.events.contains(&AuthEvent::Read {
            database: Some("main".into()),
            table: "MixedTbl".into(),
            column: "txt".into(),
            accessor: None,
        }));

        // Preparing never steps: `json(txt)` fails on the stored row when stepped,
        // yet preparing it succeeds.
        let runtime_sql =
            "SELECT CASE WHEN (json(txt) IS NOT NULL) THEN 0 ELSE 1 END FROM main.\"MixedTbl\"";
        let prepared = c
            .prepare_authorized(runtime_sql, |_| Ok(()))
            .expect("prepare does not evaluate rows");
        assert!(prepared.events.contains(&AuthEvent::Function {
            name: "json".into(),
        }));
        assert!(
            c.query(runtime_sql, &[]).is_err(),
            "stepping the same SQL fails on the row"
        );

        // Negative: double-quoted unknown names fail with SQLite's code rather than
        // falling back to string literals, and the connection's DQS_DML setting is restored.
        let before_dqs = c
            .inner()
            .expect("open")
            .db_config(rusqlite::config::DbConfig::SQLITE_DBCONFIG_DQS_DML)
            .expect("dqs before");
        let typo = c
            .prepare_authorized(
                "SELECT CASE WHEN (\"nope\" = 'x') THEN 0 ELSE 1 END FROM main.\"MixedTbl\"",
                |_| Ok(()),
            )
            .expect_err("double-quoted typo refused");
        assert_eq!(typo.server_error_code().as_deref(), Some("1"), "{typo:?}");
        assert_eq!(
            c.inner()
                .expect("open")
                .db_config(rusqlite::config::DbConfig::SQLITE_DBCONFIG_DQS_DML)
                .expect("dqs after"),
            before_dqs
        );
    }

    #[test]
    fn prepare_authorized_denies_rejected_events_and_always_removes_the_authorizer() {
        let dir = dir();
        let path = dir.path().join("deny.db");
        let mut c = Connection::open(&path, OpenMode::CreateIfMissing).expect("open");
        c.execute_batch("CREATE TABLE t (a INTEGER)").expect("ddl");

        // Denial returns the callback's refusal reason as `DbError::Refused`.
        let denied = c
            .prepare_authorized("SELECT random() FROM main.t", |event| match event {
                AuthEvent::Function { name } => Err(format!("function `{name}` is denied")),
                AuthEvent::Select | AuthEvent::Read { .. } | AuthEvent::Other(_) => Ok(()),
            })
            .expect_err("denied");
        let DbError::Refused(msg) = denied else {
            panic!("expected DbError::Refused, got {denied:?}");
        };
        assert!(msg.contains("function `random` is denied"), "{msg}");

        // After denial, the authorizer is gone: ordinary queries and DDL run freely.
        assert_eq!(count(&c, "SELECT count(*) FROM main.t"), 0);
        c.execute_batch("CREATE TABLE after_deny (x INTEGER); INSERT INTO after_deny VALUES (1)")
            .expect("ordinary DDL and DML work after denial");

        // Negative: after a syntax/prepare error, the authorizer is also gone.
        let bad = c
            .prepare_authorized("SELECT FROM", |_| Ok(()))
            .expect_err("syntax error");
        assert_eq!(bad.server_error_code().as_deref(), Some("1"), "{bad:?}");
        c.execute_batch("INSERT INTO after_deny VALUES (2)")
            .expect("ordinary DML works after prepare error");
        assert_eq!(count(&c, "SELECT count(*) FROM after_deny"), 2);
    }
}
