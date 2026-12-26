//! Database connections.
//!
//! This crate owns "there is a network": opening a connection from a connection
//! string, running statements over it, and framing a transaction. What to ask
//! the database and what the answers mean is dialect knowledge and stays in
//! `pbps-mssql` and `pbps-pg`.
//!
//! [`ledger`] holds the shapes of the `__pbps_state` ledger and the
//! `__pbps_lock` lock (SPEC §8.1). Only the shapes: the SQL that reads and
//! writes them is each engine's, so it lives beside that dialect's catalog
//! queries. Keeping the types here is what stops the ledger's meaning from
//! being defined twice. [`catalog`], [`impact`] and [`doctor`] hold the other
//! answers a connected command consumes — what a pull found, what a rename
//! touches, what `doctor` asks about — by the same rule and for the same
//! reason: one definition each, filled by whichever engine the connection is
//! to, so that `pbps-cli` can ask one question of either (DECISIONS 417).
//!
//! # Two drivers, named in two files
//!
//! ADR-0007 decision 5 built the seam so that `tiberius` was named in exactly
//! one file, making ADBC, ODBC or a different package a change to one crate.
//! ADR-0014 then measured the seam against a real second driver and found the
//! shape held — `Row`, `FromColumn`, `Param`, the four query and execute
//! methods, the transaction framing — while correcting the claim it was built
//! on: the spike *replaced* one driver, and Phase 5 has to *keep both*.
//!
//! So the rule becomes **one file per driver**. [`mssql`] names `tiberius`,
//! [`postgres`] names `tokio_postgres`, and nothing else in the workspace names
//! either. This module dispatches between them and holds no driver type: that
//! is what keeps `&mut Conn` meaning the same thing at all 22 call sites in
//! `pbps-mssql` that already had it (DECISIONS 225).

use pbps_dialect::TransactionFraming;
pub mod catalog;
pub mod doctor;
pub mod engine;
pub mod fingerprint;
pub mod impact;
pub mod ledger;
mod mssql;
mod postgres;
pub mod pull;
pub mod query;
// Cross-crate test support is opt-in because cfg(test) does not reach a
// dependency. Neither this API nor its driver hooks exists in normal builds.
#[cfg(feature = "test-request-count")]
#[doc(hidden)]
pub mod request_count;
pub mod resolver;
// The third driver module (#2950). Public because `Conn` has no row type for
// SQLite and its engine reads through this module's typed functions; see the
// module's own documentation.
pub mod sqlite;
pub mod transport;

pub use ledger::{
    LedgerEntry, LedgerError, LockHolder, LockInfo, OPERATOR_CHARS, TimelineEntry, TimelineStaged,
    TimelineState, clip_utf16, holder_application_name,
};
pub use mssql::LocalDbSelector;

/// Where the read runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransactionOwner {
    /// No transaction is open; the read opens and closes its own.
    OwnTransaction,
    /// Inside the caller's open transaction, under a savepoint that is rolled
    /// back afterwards so the path it sets goes with it (DECISIONS 418).
    CallersTransaction,
}

/// The application name every connection this process opens carries, unless
/// its connection string names one: `pbps/<pid>/<nonce>` (#1188).
///
/// It is what lets a DBA find a lock holder's sessions in `pg_stat_activity`
/// or `sys.dm_exec_sessions`. The nonce keeps a later process that reuses the
/// pid from answering for this one; the whole stays under PostgreSQL's
/// 63-byte limit, which the server would otherwise cut it to. A name the
/// connection string gives is kept: it was asked for, and the lock records
/// whichever name the session really has.
#[must_use]
pub fn session_application_name() -> &'static str {
    static NAME: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    NAME.get_or_init(|| format!("pbps/{}/{:08x}", std::process::id(), rand::random::<u32>()))
}

mod diagnostic;
pub use diagnostic::{DriverDiagnostic, ErrorPosition};

#[derive(Debug, thiserror::Error)]
pub enum DbError {
    #[error("the connection string is malformed: {0}")]
    BadConnectionString(String),

    /// `reason` and not `source`: its text already ends with the I/O error, so
    /// it is not also exposed as `source()`. A chain renderer (`main.rs`'s
    /// `{e:#}`, `ledger_safe_reason`'s walk) printed it twice otherwise:
    /// "Connection refused (os error 111): Connection refused (os error 111)"
    /// (#1018). thiserror treats a field *named* `source` as the source even
    /// without `#[source]`, which is why the name changed and not only the
    /// attribute.
    #[error("cannot reach `{addr}`: {reason}")]
    Connect {
        addr: String,
        reason: std::io::Error,
    },

    #[error(
        "`{addr}` did not answer within {}s.\n\
         The host is unreachable or a firewall is dropping the connection rather than refusing it.",
        after.as_secs()
    )]
    ConnectTimeout {
        addr: String,
        /// The budget that ran out. Usually [`CONNECT_TIMEOUT`], but a
        /// PostgreSQL connection string may ask for a smaller one (issue
        /// #113) — carried per instance rather than read from the constant,
        /// or the message would claim a budget larger than the one that was
        /// actually spent.
        after: std::time::Duration,
    },

    /// The driver reported a failure — the server refused the statement, or
    /// the protocol broke.
    ///
    /// Flat text, an optional code and neutral transient diagnostics, rather
    /// than the driver's own error type.
    /// A variant holding one driver's type would put that driver's name into
    /// every signature that mentions `DbError`, which is exactly what the seam
    /// exists to prevent, and with two drivers it could only hold one of them.
    ///
    /// Built by the driver conversions only. Tool-authored refusals use
    /// [`DbError::Refused`]; additional context uses [`DbError::context`]
    /// instead of interpolating an error into another `Driver` message.
    /// Keeping the server's text separate lets durable diagnostics redact it
    /// without losing this tool's remediation (DECISIONS 455, 456).
    #[error("{message}")]
    Driver {
        message: String,
        code: Option<String>,
        diagnostic: Option<Box<DriverDiagnostic>>,
    },

    /// Tool-authored context around an existing failure. `message` must never
    /// interpolate the source: its text may name undeclared row values.
    /// `Display` deliberately prints only this frame; the error chain carries
    /// the original diagnosis to the operator and lets ledger redaction treat
    /// each frame separately (DECISIONS 456).
    #[error("{message}")]
    Context {
        message: String,
        #[source]
        source: Box<DbError>,
    },

    /// This workspace's own refusal, composed of its own text — never a
    /// server's. `pbps-pg` and `pbps-mssql` reach for this instead of
    /// [`DbError::Driver`] for a check they ran themselves and are reporting
    /// in their own words: a catalog read outside the transaction it needs,
    /// an unsafe data trigger, a vanished catalog row. None of these carry a
    /// server error code — a real one belongs on the `Driver` it was read
    /// from, not invented here — so there is no field for one.
    ///
    /// The split exists for `pbps-cli`'s `engine::ledger_safe_reason`
    /// (DECISIONS 455): it redacts a `Driver`'s message to its code because
    /// that message can be, or embed, a server-supplied sentence naming a row
    /// value nobody declared to this tool; a `Refused` message never can be,
    /// by construction, so it always passes through unchanged.
    #[error("{0}")]
    Refused(String),

    /// A deadline this workspace set ran out. Its own variant, not a
    /// [`DbError::Refused`] sentence, so a caller tells "took too long" (the
    /// answer is unknown) from "refused" (the answer is no) without reading
    /// text (DEC-2401.4). The text is the caller's own, never a server's.
    #[error("{0}")]
    DeadlineExceeded(&'static str),

    /// The server was reached and is not the session the connection string
    /// requires (`target_session_attrs`).
    ///
    /// Its own variant because it is the one connection failure that is not
    /// about *reaching* a server: `cannot reach {addr}` would be false, and the
    /// fix is to point the string at a different server rather than to open a
    /// port. It does not make the three of ADR-0014 §3 into four — those three
    /// are how a socket can fail, and this is a server that answered.
    #[error("`{addr}` is a {found} session, and this connection string requires {wanted}")]
    WrongSession {
        addr: String,
        wanted: &'static str,
        found: &'static str,
    },

    /// The server answered, and is a release older than pbps supports
    /// (DEC-2151.1). Refused where the connection opens, before any read, so a
    /// command on an old server says why instead of failing partway through a
    /// catalog query on a column that release does not have.
    ///
    /// A connection failure like [`DbError::WrongSession`], and reported where
    /// that one is: the server answered, and is not one this tool can work
    /// with. `found` is composed from `server_version_num`, never the server's
    /// own `server_version` text, so the message is this tool's words only.
    #[error("{engine} {found} is not supported; pbps needs {engine} {minimum} or later")]
    UnsupportedServer {
        engine: &'static str,
        found: String,
        minimum: &'static str,
    },

    /// A catalog row did not have the shape the query promised — a bug in the
    /// introspection SQL, not bad data in the database.
    #[error("unexpected row shape: {0}")]
    BadRow(String),
}

impl DbError {
    pub fn diagnostic(&self) -> Option<&DriverDiagnostic> {
        match self {
            Self::Driver { diagnostic, .. } => diagnostic.as_deref(),
            Self::Context { source, .. } => source.diagnostic(),
            Self::BadConnectionString(_)
            | Self::Connect { .. }
            | Self::ConnectTimeout { .. }
            | Self::Refused(_)
            | Self::DeadlineExceeded(_)
            | Self::WrongSession { .. }
            | Self::UnsupportedServer { .. }
            | Self::BadRow(_) => None,
        }
    }
    /// Adds this tool's own explanation without flattening the source into it.
    pub fn context(self, message: impl Into<String>) -> Self {
        Self::Context {
            message: message.into(),
            source: Box::new(self),
        }
    }

    /// The server's own error code, when the failure came from the server
    /// rather than from the connection.
    ///
    /// Exposed as text and not interpreted here: what `208` or `42P01` *mean*
    /// is one engine's vocabulary, and this crate deliberately holds none of
    /// either —
    /// a dialect's error codes belong in that dialect's crate. What this crate
    /// owns is that the code is reachable at all without a second crate naming
    /// `tiberius`.
    ///
    /// Text rather than a number, because a number is one engine's shape too:
    /// PostgreSQL's SQLSTATE is five characters that may be letters (`42P01`),
    /// and an `Option<u32>` here was a T-SQL type under a neutral name
    /// (ADR-0014 §1, DECISIONS 193). Owned, because one driver hands back a
    /// number and there is no string in the error for a `&str` to borrow.
    pub fn server_error_code(&self) -> Option<String> {
        // Enumerated rather than wildcarded, as `wildcard_enum_match_arm`
        // requires: a variant added later must be looked at here, because the
        // answer "no code" is the one a caller reads as "not the case I am
        // asking about" and would silently apply to it.
        match self {
            DbError::Driver { code, .. } => code.clone(),
            DbError::Context { source, .. } => source.server_error_code(),
            DbError::BadConnectionString(_)
            | DbError::Connect { .. }
            | DbError::ConnectTimeout { .. }
            | DbError::WrongSession { .. }
            | DbError::UnsupportedServer { .. }
            | DbError::BadRow(_)
            // A tool-composed refusal never carries a server code — a real
            // one belongs on the `Driver` it was read from, never invented
            // here (see `Refused`'s own doc comment).
            | DbError::Refused(_)
            | DbError::DeadlineExceeded(_) => None,
        }
    }
}

/// How long to wait for the TCP connection before giving up.
///
/// Long enough for a slow VPN or a container still starting, short enough that
/// a pipeline blocked by a firewall reports it while someone is still watching.
/// It bounds only the connect; a query against a reachable server is not
/// hurried, because a long-running ALTER is exactly what this tool exists to
/// run.
pub const CONNECT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

/// Opens a TCP socket to `addr`, bounded by `budget`, giving every address the
/// name resolves to a chance inside it.
///
/// One place, used by both drivers, because "there is a network" is this
/// crate's and neither driver's — and because the bug this shape had was the
/// same on both sides of the seam.
///
/// `tokio::net::TcpStream::connect(host)` resolves the name and tries the
/// addresses **in turn**, returning the last error; a timeout wrapped around it
/// bounds the *whole loop*. So one address that drops packets spends the entire
/// budget and a healthy second address is never tried, and a dual-stack
/// endpoint whose IPv6 address is black-holed is reported unreachable while it
/// is reachable. Refusing work against a server that is up is the failure this
/// project puts first.
///
/// The budget is divided as it is spent — each attempt gets what is left,
/// divided by how many addresses are left — so the total is still `budget`
/// however many addresses there are, an address that refuses at once hands its
/// share to the rest, and the last one gets whatever remains. Fixed shares
/// would have made a slow-but-answering server fail behind a dead one.
///
/// `budget` is [`CONNECT_TIMEOUT`] for every caller except the PostgreSQL
/// driver, which may ask for less: see `postgres::connect_budget` for why a
/// larger request is refused rather than silently capped (issue #113).
///
/// `shuffle` reorders the resolved addresses before any of them is tried —
/// PostgreSQL's `load_balance_hosts=random`, the one connection-string setting
/// that changes address *order* rather than a socket option. SQL Server has no
/// such setting, so its caller always passes `false`.
pub(crate) async fn open_socket(
    addr: &str,
    budget: std::time::Duration,
    shuffle: bool,
) -> Result<tokio::net::TcpStream, DbError> {
    let started = tokio::time::Instant::now();

    // Resolution is inside the budget too: a DNS server that does not answer is
    // one of the ways an endpoint fails to be reachable.
    let addresses: Vec<std::net::SocketAddr> =
        match tokio::time::timeout(budget, tokio::net::lookup_host(addr)).await {
            Ok(Ok(found)) => found.collect(),
            Ok(Err(source)) => {
                return Err(DbError::Connect {
                    addr: addr.to_owned(),
                    reason: source,
                });
            }
            Err(_elapsed) => {
                return Err(DbError::ConnectTimeout {
                    addr: addr.to_owned(),
                    after: budget,
                });
            }
        };
    // A name that resolves to nothing is not a name that refused: it has to say
    // which of the two happened, or the reader goes and looks at the firewall.
    if addresses.is_empty() {
        return Err(DbError::Connect {
            addr: addr.to_owned(),
            reason: std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "the name resolved to no address",
            ),
        });
    }
    let addresses = order_addresses(addresses, shuffle, &mut rand::rng());
    let left = budget.checked_sub(started.elapsed()).unwrap_or_default();
    // `after: budget` here, not `left` — DECISIONS 232's own budget-division
    // rule turned against a first draft of this function: `connect_any` only
    // knows the share of the budget resolution left it (`left`), which is
    // always a little less than `budget` — even a numeric address resolves in
    // some nonzero time — and `Duration::as_secs()` truncates rather than
    // rounds, so reporting `left` could read a whole second short of what was
    // actually asked for. Caught by the live suite on this branch's first
    // run (`29.999979671s` reported where the string asked for `30s`), fixed
    // by reporting what the caller asked for — `budget` — rather than what
    // one sub-step of it was left holding.
    connect_any(addr, addresses, left)
        .await
        .map_err(|error| match error {
            DbError::ConnectTimeout { addr, .. } => DbError::ConnectTimeout {
                addr,
                after: budget,
            },
            // Enumerated rather than wildcarded, same as `DbError::server_error_code`:
            // `connect_any` in fact returns only `Connect` or `ConnectTimeout`, but
            // the compiler does not know that from the return type, and a variant
            // added later must be looked at here rather than silently pass through.
            error @ (DbError::BadConnectionString(_)
            | DbError::Connect { .. }
            | DbError::Driver { .. }
            | DbError::Context { .. }
            | DbError::Refused(_)
            | DbError::DeadlineExceeded(_)
            | DbError::WrongSession { .. }
            | DbError::UnsupportedServer { .. }
            | DbError::BadRow(_)) => error,
        })
}

/// Reorders the resolved addresses when the connection string asked for it,
/// before [`connect_any`] tries any of them.
///
/// `tokio-postgres`'s own `connect_host` does the same thing to the same
/// list — `addrs.shuffle(&mut rand::rng())` over the `Vec<SocketAddr>`
/// `lookup_host` returned — right before trying each in turn. `Disable` (the
/// default, and the only option SQL Server's ADO.NET strings have no
/// equivalent of) leaves resolution order alone.
///
/// `rng` is a parameter rather than `rand::rng()` called inside, so a test can
/// hand it a seeded one and assert the exact permutation instead of only the
/// multiset.
fn order_addresses(
    mut addresses: Vec<std::net::SocketAddr>,
    shuffle: bool,
    rng: &mut impl rand::Rng,
) -> Vec<std::net::SocketAddr> {
    if shuffle {
        use rand::seq::SliceRandom;
        addresses.shuffle(rng);
    }
    addresses
}

/// Tries each address in turn inside one budget, and says which way it failed.
///
/// The budget is divided as it is spent — each attempt gets what is left,
/// divided by how many addresses are left — so the total is what the caller
/// gave however many addresses there are, an address that refuses at once hands
/// its share to the rest, and the last one gets whatever remains. Fixed shares
/// would make a slow-but-answering server fail behind a dead one.
///
/// Split out from [`open_socket`] so that a test can choose the order and the
/// budget: resolution order is the operating system's, and a test that depends
/// on it passes or fails by luck.
async fn connect_any(
    addr: &str,
    addresses: Vec<std::net::SocketAddr>,
    budget: std::time::Duration,
) -> Result<tokio::net::TcpStream, DbError> {
    let started = tokio::time::Instant::now();
    let mut remaining = addresses.len();
    let mut last: Option<std::io::Error> = None;
    for address in addresses {
        let Some(left) = budget.checked_sub(started.elapsed()) else {
            break;
        };
        let share = left / u32::try_from(remaining).unwrap_or(u32::MAX);
        remaining -= 1;
        match tokio::time::timeout(share, tokio::net::TcpStream::connect(address)).await {
            Ok(Ok(socket)) => return Ok(socket),
            Ok(Err(source)) => last = Some(source),
            // Out of time for *this* address, not for the endpoint: the next
            // one may answer at once.
            Err(_elapsed) => {}
        }
    }
    // A refusal from some address outranks the clock: it is the more specific
    // answer, and the one whose fix the reader can act on. Only when no address
    // ever answered at all is this the dropped-packets case.
    match last {
        Some(source) => Err(DbError::Connect {
            addr: addr.to_owned(),
            reason: source,
        }),
        None => Err(DbError::ConnectTimeout {
            addr: addr.to_owned(),
            after: budget,
        }),
    }
}

/// One row of a result set, from whichever driver produced it.
pub enum Row {
    Mssql(mssql::Row),
    Postgres(postgres::Row),
}

/// A type that can be read out of a result column.
///
/// A **closed set**, like [`Param`], and for the same reason turned the other
/// way round. It used to be a blanket implementation over whatever the driver
/// could convert, which cost no per-type work — but two blanket implementations,
/// one per driver, overlap, and coherence refuses them.
///
/// Written out, the set is what the workspace actually reads: `&str`, `i32`,
/// `i64`, `i16`, `u8` and `bool`. That list came from the compiler and not from
/// reading the source, which matters — counted by eye it looked like three,
/// because `bool`, `i16` and `u8` reach the seam through
/// `get(&row, "max_length")` with the type inferred from the struct field it
/// lands in and never spelled at the call site. What this buys is a read surface
/// as deliberate as the bind surface: a column of some other type now needs a
/// line here, which is the point (DECISIONS 225).
///
/// The set is not engine-neutral, and pretending otherwise would be the bug it
/// exists to prevent. `u8` is SQL Server's `tinyint`, read for a column's
/// precision and scale; PostgreSQL has no unsigned type, so its arm refuses
/// rather than converting — see `postgres::Row::u8_by_name`.
pub trait FromColumn<'a>: Sized {
    fn from_column(row: &'a Row, col: &str) -> Result<Option<Self>, DbError>;
    fn from_index(row: &'a Row, idx: usize) -> Result<Option<Self>, DbError>;
}

impl<'a> FromColumn<'a> for &'a str {
    fn from_column(row: &'a Row, col: &str) -> Result<Option<Self>, DbError> {
        match row {
            Row::Mssql(r) => r.str_by_name(col),
            Row::Postgres(r) => r.str_by_name(col),
        }
    }

    fn from_index(row: &'a Row, idx: usize) -> Result<Option<Self>, DbError> {
        match row {
            Row::Mssql(r) => r.str_at(idx),
            Row::Postgres(r) => r.str_at(idx),
        }
    }
}

impl FromColumn<'_> for i32 {
    fn from_column(row: &Row, col: &str) -> Result<Option<Self>, DbError> {
        match row {
            Row::Mssql(r) => r.i32_by_name(col),
            Row::Postgres(r) => r.i32_by_name(col),
        }
    }

    fn from_index(row: &Row, idx: usize) -> Result<Option<Self>, DbError> {
        match row {
            Row::Mssql(r) => r.i32_at(idx),
            Row::Postgres(r) => r.i32_at(idx),
        }
    }
}

impl FromColumn<'_> for i16 {
    fn from_column(row: &Row, col: &str) -> Result<Option<Self>, DbError> {
        match row {
            Row::Mssql(r) => r.i16_by_name(col),
            Row::Postgres(r) => r.i16_by_name(col),
        }
    }

    fn from_index(row: &Row, idx: usize) -> Result<Option<Self>, DbError> {
        match row {
            Row::Mssql(r) => r.i16_at(idx),
            Row::Postgres(r) => r.i16_at(idx),
        }
    }
}

impl FromColumn<'_> for u8 {
    fn from_column(row: &Row, col: &str) -> Result<Option<Self>, DbError> {
        match row {
            Row::Mssql(r) => r.u8_by_name(col),
            Row::Postgres(r) => r.u8_by_name(col),
        }
    }

    fn from_index(row: &Row, idx: usize) -> Result<Option<Self>, DbError> {
        match row {
            Row::Mssql(r) => r.u8_at(idx),
            Row::Postgres(r) => r.u8_at(idx),
        }
    }
}

impl FromColumn<'_> for bool {
    fn from_column(row: &Row, col: &str) -> Result<Option<Self>, DbError> {
        match row {
            Row::Mssql(r) => r.bool_by_name(col),
            Row::Postgres(r) => r.bool_by_name(col),
        }
    }

    fn from_index(row: &Row, idx: usize) -> Result<Option<Self>, DbError> {
        match row {
            Row::Mssql(r) => r.bool_at(idx),
            Row::Postgres(r) => r.bool_at(idx),
        }
    }
}

impl FromColumn<'_> for i64 {
    fn from_column(row: &Row, col: &str) -> Result<Option<Self>, DbError> {
        match row {
            Row::Mssql(r) => r.i64_by_name(col),
            Row::Postgres(r) => r.i64_by_name(col),
        }
    }

    fn from_index(row: &Row, idx: usize) -> Result<Option<Self>, DbError> {
        match row {
            Row::Mssql(r) => r.i64_at(idx),
            Row::Postgres(r) => r.i64_at(idx),
        }
    }
}

impl Row {
    /// Reads one column by name; `None` when it is NULL.
    pub fn try_get<'a, T: FromColumn<'a>>(&'a self, col: &str) -> Result<Option<T>, DbError> {
        T::from_column(self, col)
    }

    /// Reads one column by position; `None` when it is NULL.
    ///
    /// Position is the wrong way to read a catalog query and the right way to
    /// read a preflight probe: a probe's SQL is generated from the plan, so its
    /// single count column has no name anyone can rely on.
    pub fn try_get_at<'a, T: FromColumn<'a>>(&'a self, idx: usize) -> Result<Option<T>, DbError> {
        T::from_index(self, idx)
    }
}

/// A value bound into a parameterized statement.
///
/// A closed set rather than a trait: these are the only shapes the ledger and
/// the impact queries bind, and an enum is what lets the driver stay unnamed
/// outside this file. Adding a variant is deliberate work, which is the point —
/// a parameter that is not one of these usually means SQL is being built where
/// it should not be.
#[derive(Clone, Copy, Debug)]
pub enum Param<'a> {
    I32(i32),
    I64(i64),
    Str(&'a str),
    /// A string that may be NULL — a ledger entry's git sha, checksum or reason.
    OptStr(Option<&'a str>),
}

impl From<i32> for Param<'_> {
    fn from(v: i32) -> Self {
        Param::I32(v)
    }
}

impl From<i64> for Param<'_> {
    fn from(v: i64) -> Self {
        Param::I64(v)
    }
}

impl<'a> From<&'a str> for Param<'a> {
    fn from(v: &'a str) -> Self {
        Param::Str(v)
    }
}

impl<'a> From<Option<&'a str>> for Param<'a> {
    fn from(v: Option<&'a str>) -> Self {
        Param::OptStr(v)
    }
}

/// Which driver a connection speaks.
///
/// Not `DialectName`: that is `pbps.yml`'s word for which SQL a project is
/// written in, and this crate holds no SQL and does not read the project's
/// configuration. The two correspond one to one today and are still different
/// questions, and keeping them apart is what stops `pbps-db` from depending on
/// `pbps-config`. The CLI maps one to the other in a match the compiler makes
/// exhaustive, so a third engine cannot be added without answering this.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Driver {
    Mssql,
    Postgres,
    Sqlite,
}

impl Driver {
    /// Every driver this crate can open, in canonical order.
    ///
    /// Tied to `pbps_config::DialectName::ALL` by a bijection test in
    /// `pbps-cli` (which sees both crates; `pbps-db` does not depend on
    /// `pbps-config`).
    pub const ALL: &'static [Self] = &[Self::Mssql, Self::Postgres, Self::Sqlite];
}

/// An open connection.
///
/// An enum rather than a trait object or a type parameter, decided with both
/// implementations in hand as ADR-0007 decision 3 asks. What each of the three
/// would have cost is in DECISIONS 225; the short of it is that the enum is the
/// only one of them that leaves `&mut Conn` meaning the same thing at the 22
/// call sites that already had it, and that it is the shape [`Param`] chose in
/// this same file, for this same reason, before there was a second driver.
pub enum Conn {
    // Boxed because the two clients are 1,416 and 168 bytes: unboxed, every
    // `Conn` — and every `Result` carrying one — would be the larger of them
    // whichever driver is in use.
    Mssql(Box<mssql::Conn>),
    Postgres(Box<postgres::Conn>),
    /// A database file, opened in this process. Its "connection string" is
    /// the file's path. Boxed like the others, though it is small, so that
    /// every variant is one pointer.
    Sqlite(Box<sqlite::Connection>),
}

/// The refusal of a row-returning call on a SQLite connection.
///
/// [`Row`] is read by column name and a SQLite record has positions only, so
/// there is no `Row` for it. The engine's own code reads through
/// [`Conn::sqlite`] and the typed functions of [`sqlite::Connection`]. A
/// neutral query that arrives here was written in another engine's SQL, and
/// refusing it by name is how that is found.
fn no_sqlite_rows(what: &str) -> DbError {
    DbError::Refused(format!(
        "{what} is not available on a SQLite connection; SQLite is read through its own typed queries"
    ))
}

fn sqlite_value(param: &Param<'_>) -> sqlite::Value {
    match param {
        Param::I32(n) => sqlite::Value::Integer(i64::from(*n)),
        Param::I64(n) => sqlite::Value::Integer(*n),
        Param::Str(text) => sqlite::Value::Text((*text).to_owned()),
        Param::OptStr(Some(text)) => sqlite::Value::Text((*text).to_owned()),
        Param::OptStr(None) => sqlite::Value::Null,
    }
}

impl Conn {
    /// Which driver this connection is over — and so which engine it is to.
    ///
    /// The one fact a caller may read off a connection: the dialect-level
    /// dispatch in `pbps-cli` chooses an engine's catalog, ledger and impact
    /// functions by it, the way this enum chooses a driver. Reading it is not
    /// naming a driver type (constraint 9): the variant says *which*, and the
    /// client inside stays this crate's.
    /// The session time zone this target reads an offset-less date/time value
    /// in, as the session reported it before pbps set anything
    /// (DEC-1916.1). `None` on an engine with no session zone: SQL Server's
    /// `datetimeoffset` carries its offset or is read as `+00:00`.
    #[must_use]
    pub fn session_zone(&self) -> Option<&pbps_model::SessionZone> {
        match self {
            // SQLite has no session zone: its date and time functions read
            // text, and nothing offset-less is converted on the way in.
            Conn::Mssql(_) | Conn::Sqlite(_) => None,
            Conn::Postgres(c) => Some(c.zone()),
        }
    }

    #[must_use]
    pub const fn driver(&self) -> Driver {
        match self {
            Conn::Mssql(_) => Driver::Mssql,
            Conn::Postgres(_) => Driver::Postgres,
            Conn::Sqlite(_) => Driver::Sqlite,
        }
    }

    /// The SQLite connection inside, for the SQLite engine's own code, or
    /// `None` on a server engine's connection. The one accessor: everything
    /// SQLite-specific goes through the typed functions of
    /// [`sqlite::Connection`], never through this enum's row-returning calls.
    pub fn sqlite(&mut self) -> Option<&mut sqlite::Connection> {
        match self {
            Conn::Sqlite(c) => Some(c),
            Conn::Mssql(_) | Conn::Postgres(_) => None,
        }
    }

    /// Creates the database a connection string names, and connects to it.
    ///
    /// Only SQLite has an answer: the string is a file's path, and a missing
    /// file is created empty (its directory must exist). It is a separate
    /// entry because [`Conn::connect`] must never create one, so that a
    /// mistyped path is refused and does not become a new, empty database.
    /// An existing file is opened as it is. A server engine's database is
    /// created by its administrator, and asking here is refused.
    pub fn create(driver: Driver, connection_string: &str) -> Result<Self, DbError> {
        match driver {
            Driver::Sqlite => Ok(Conn::Sqlite(Box::new(sqlite::Connection::open(
                std::path::Path::new(connection_string),
                sqlite::OpenMode::CreateIfMissing,
            )?))),
            Driver::Mssql | Driver::Postgres => Err(DbError::Refused(
                "creating the database is implemented for SQLite only; a server's database is created by its administrator".into(),
            )),
        }
    }

    /// Connects, in whichever string form the driver's own tooling uses.
    ///
    /// ADR-0014's seam table said this signature was unchanged. That was
    /// measured by *replacing* one driver with another; keeping both needs the
    /// caller to say which, and the ADR's own verdict makes the correction —
    /// "the spike replaced one driver with another behind the same shape. Phase
    /// 5 has to keep both, selected per project, and that is not the same
    /// test."
    pub async fn connect(driver: Driver, connection_string: &str) -> Result<Self, DbError> {
        match driver {
            Driver::Mssql => Ok(Conn::Mssql(Box::new(
                mssql::Conn::connect(connection_string).await?,
            ))),
            Driver::Postgres => Ok(Conn::Postgres(Box::new(
                postgres::Conn::connect(connection_string).await?,
            ))),
            // The string is the file's path, and the file must exist
            // ([`Conn::create`] is the entry that may create it). Opening is
            // called here directly, not on a blocking thread: the library
            // runs in the calling thread and there is no server to wait for.
            Driver::Sqlite => Ok(Conn::Sqlite(Box::new(sqlite::Connection::open(
                std::path::Path::new(connection_string),
                sqlite::OpenMode::ExistingOnly,
            )?))),
        }
    }

    /// [`Conn::connect`] naming the session `application_name` from its first
    /// packet. SQL Server marks its sessions with a temporary table instead.
    pub async fn connect_named(
        driver: Driver,
        connection_string: &str,
        application_name: &str,
    ) -> Result<Self, DbError> {
        match driver {
            // Neither has a session name to set.
            Driver::Mssql | Driver::Sqlite => Self::connect(driver, connection_string).await,
            Driver::Postgres => Ok(Conn::Postgres(Box::new(
                postgres::Conn::connect_named(connection_string, application_name).await?,
            ))),
        }
    }

    /// [`Conn::connect`] to another database on the server the string names,
    /// as another login when one is given. PostgreSQL only: the resolver
    /// that needs it has no SQL Server adapter (#1672).
    pub async fn connect_with(
        driver: Driver,
        connection_string: &str,
        database: &str,
        login: Option<(&str, &str)>,
    ) -> Result<Self, DbError> {
        match driver {
            Driver::Mssql | Driver::Sqlite => Err(DbError::Refused(
                "a connection to another database is implemented for PostgreSQL only".into(),
            )),
            Driver::Postgres => Ok(Conn::Postgres(Box::new(
                postgres::Conn::connect_with(connection_string, database, login).await?,
            ))),
        }
    }

    /// Runs one query with no parameters and returns every row.
    ///
    /// Introspection queries are static SQL against the catalog views; nothing
    /// user-controlled is interpolated into them, which is why this takes no
    /// parameters — a parameter here would mean someone is building SQL where
    /// they should not be. Where a *value* genuinely has to reach the server —
    /// a state snapshot, an operator's name — that is [`Conn::query_with`] and
    /// [`Conn::execute_with`], which bind it rather than paste it.
    pub async fn query(&mut self, sql: &str) -> Result<Vec<Row>, DbError> {
        match self {
            Conn::Mssql(c) => Ok(c.query(sql).await?.into_iter().map(Row::Mssql).collect()),
            Conn::Postgres(c) => Ok(c.query(sql).await?.into_iter().map(Row::Postgres).collect()),
            Conn::Sqlite(_) => Err(no_sqlite_rows("a query returning rows")),
        }
    }

    /// [`Conn::query`] for a text this transaction sends again and again.
    ///
    /// PostgreSQL parses it once and keeps the statement until [`Conn::begin`],
    /// [`Conn::commit`] or [`Conn::rollback`], or until 16 other texts have
    /// been used more recently; it is executed on every call, so the rows are
    /// the ones the same text sent fresh would return. A transaction opened or
    /// closed by hand through [`Conn::execute`] does not end that lifetime.
    /// SQL Server keeps its own plan cache by text, so this is [`Conn::query`]
    /// there.
    pub async fn query_reused(&mut self, sql: &str) -> Result<Vec<Row>, DbError> {
        match self {
            Conn::Postgres(c) => Ok(c
                .query_reused(sql)
                .await?
                .into_iter()
                .map(Row::Postgres)
                .collect()),
            Conn::Mssql(_) | Conn::Sqlite(_) => self.query(sql).await,
        }
    }

    /// Drops what [`Conn::query_reused`] kept, at a transaction's edge.
    fn forget_reused(&mut self) {
        match self {
            Conn::Postgres(c) => c.forget_reused(),
            Conn::Mssql(_) | Conn::Sqlite(_) => {}
        }
    }

    /// Describes one statement without executing it, borrowing this connection
    /// until the caller has checked its result types and consumed the query.
    pub async fn prepare_query(&mut self, sql: &str) -> Result<query::PreparedQuery<'_>, DbError> {
        match self {
            Conn::Postgres(conn) => {
                let prepared = conn.prepare_query(sql).await?;
                Ok(query::PreparedQuery { conn, prepared })
            }
            Conn::Mssql(_) => Err(DbError::Refused(
                "prepared assertion queries are implemented for PostgreSQL only".into(),
            )),
            Conn::Sqlite(_) => Err(no_sqlite_rows("a prepared assertion query")),
        }
    }

    /// Completes one bounded result stream, consuming its connection so an
    /// unfinished query can never be followed by a new assertion on that session.
    /// PostgreSQL runners use prepare_query first to vet binary result capability.
    pub async fn query_bounded(
        self,
        sql: &str,
        timeout: std::time::Duration,
    ) -> Result<query::QueryEvidence, DbError> {
        match self {
            Conn::Mssql(conn) => conn.query_bounded(sql, timeout).await,
            Conn::Postgres(mut conn) => {
                let prepared = conn.prepare_query(sql).await?;
                conn.query_prepared_bounded(prepared, timeout).await
            }
            Conn::Sqlite(_) => Err(no_sqlite_rows("a bounded assertion query")),
        }
    }

    /// Runs one batch of statements and discards any results.
    pub async fn execute(&mut self, sql: &str) -> Result<(), DbError> {
        match self {
            Conn::Mssql(c) => c.execute(sql).await,
            Conn::Postgres(c) => c.execute(sql).await,
            // Called in place: the borrow cannot move to a blocking thread,
            // and a call abandoned half-way on another thread could leave a
            // statement running after its caller was dropped. The price is
            // that nothing else on the runtime runs while this waits.
            Conn::Sqlite(c) => c.execute_batch(sql),
        }
    }

    /// Runs one parameterized query and returns every row.
    ///
    /// The placeholder syntax is the driver's — `@P1` on SQL Server, `$1` on
    /// PostgreSQL — because the SQL around it is the dialect's too.
    pub async fn query_with(
        &mut self,
        sql: &str,
        params: &[Param<'_>],
    ) -> Result<Vec<Row>, DbError> {
        match self {
            Conn::Mssql(c) => Ok(c
                .query_with(sql, params)
                .await?
                .into_iter()
                .map(Row::Mssql)
                .collect()),
            Conn::Postgres(c) => Ok(c
                .query_with(sql, params)
                .await?
                .into_iter()
                .map(Row::Postgres)
                .collect()),
            Conn::Sqlite(_) => Err(no_sqlite_rows("a parameterized query returning rows")),
        }
    }

    /// Runs one parameterized statement and returns the number of rows affected.
    ///
    /// The ledger is the only thing that writes *data*, and everything it writes
    /// is user-supplied: a reason, an operator's name, a whole JSON snapshot.
    /// Binding is not politeness here — a `'` in an operator's name would end
    /// the statement.
    pub async fn execute_with(&mut self, sql: &str, params: &[Param<'_>]) -> Result<u64, DbError> {
        match self {
            Conn::Mssql(c) => c.execute_with(sql, params).await,
            Conn::Postgres(c) => c.execute_with(sql, params).await,
            Conn::Sqlite(c) => {
                let values: Vec<_> = params.iter().map(sqlite_value).collect();
                c.execute(sql, &values)
            }
        }
    }

    /// Opens a transaction with the dialect's own statement.
    ///
    /// What the statement has to say is the dialect's business — SQL Server's
    /// carries `SET XACT_ABORT ON`, without which a failed statement halfway
    /// through a plan leaves the earlier ones committable — and it is asked
    /// for rather than held here, so this crate keeps to what it owns: that a
    /// transaction is opened, and closed again on every path (ADR-0014 §2).
    ///
    /// SQLite's goes through its own function: foreign-key enforcement has to
    /// be set and read back before the statement, because inside a
    /// transaction the setting is ignored without an error.
    pub async fn begin(&mut self, framing: &TransactionFraming) -> Result<(), DbError> {
        self.forget_reused();
        match self {
            Conn::Sqlite(c) => c.begin(framing),
            Conn::Mssql(_) | Conn::Postgres(_) => self.execute(&framing.begin).await,
        }
    }

    /// Opens a SQLite transaction with foreign key enforcement off, held by a
    /// guard that restores it on every way out (DEC-2950.22). Refused on a
    /// server engine.
    pub fn begin_without_foreign_keys(
        &mut self,
        framing: &TransactionFraming,
    ) -> Result<sqlite::ForeignKeysOff<'_>, DbError> {
        sqlite::ForeignKeysOff::begin(self, framing)
    }

    pub async fn commit(&mut self, framing: &TransactionFraming) -> Result<(), DbError> {
        self.forget_reused();
        match self {
            Conn::Sqlite(c) => c.commit(framing),
            Conn::Mssql(_) | Conn::Postgres(_) => self.execute(&framing.commit).await,
        }
    }

    /// Rolls back. The dialect's statement is expected to tolerate a
    /// transaction the server has already killed, so that its own error cannot
    /// replace the real failure — the statement that broke — with a second one.
    pub async fn rollback(&mut self, framing: &TransactionFraming) -> Result<(), DbError> {
        self.forget_reused();
        match self {
            Conn::Sqlite(c) => c.rollback(framing),
            Conn::Mssql(_) | Conn::Postgres(_) => self.execute(&framing.rollback).await,
        }
    }

    /// Pours rows into an empty copy, as the dialect spells it, in a
    /// transaction of the pour's own that is always rolled back (ADR-0021).
    ///
    /// The outer error is the framing's: a transaction that cannot open or
    /// close is not an answer about the data, and one left open would take
    /// the plan's own `BEGIN` inside it.
    pub async fn pour(&mut self, pour: &pbps_dialect::Pour) -> Result<ProbeAnswer, DbError> {
        self.begin(&pour.framing).await?;
        let answer = self.pour_batches(pour).await;
        self.rollback(&pour.framing).await?;
        Ok(answer)
    }

    /// The batches of one pour, stopping at the first that answers. A failure
    /// leaves the transaction aborted, and [`Self::pour`]'s rollback ends it.
    /// A batch that stops with no answer after earlier ones counted rows that
    /// break the change keeps those counts: the rows still break it, and the
    /// plan is refused by them (DEC-3442.3).
    async fn pour_batches(&mut self, pour: &pbps_dialect::Pour) -> ProbeAnswer {
        let batches = match self.query(&pour.batches).await {
            Ok(rows) => rows,
            Err(e) => return stopped(&e, pour.shape),
        };
        // No batch is no row read, which is not "every value converts".
        if batches.is_empty() {
            return ProbeAnswer::unchecked("the table gave no batch to read");
        }
        let mut totals = vec![0i64; pour.counts.len()];
        for batch in &batches {
            if let Some(reason) = batch.try_get_at::<&str>(2).ok().flatten() {
                return ProbeAnswer::unchecked(reason);
            }
            // A shape has no rows to cut: its statement takes no bounds, and
            // a utility statement takes no parameter (measured: `expected 0
            // parameters but got 2`).
            let bounds = if pour.shape {
                None
            } else {
                let (Some(first), Some(end)) = (
                    batch.try_get_at::<i64>(0).ok().flatten(),
                    batch.try_get_at::<i64>(1).ok().flatten(),
                ) else {
                    return ProbeAnswer::unchecked("a batch came back without its bounds");
                };
                Some((first, end))
            };
            for statement in &pour.before {
                if let Err(e) = self.execute(statement).await {
                    return stopped_after(&totals, &e, pour.shape);
                }
            }
            let ran = match bounds {
                Some((first, end)) => self
                    .execute_with(&pour.rows, &[first.into(), end.into()])
                    .await
                    .map(drop),
                None => self.execute(&pour.rows).await,
            };
            if let Err(e) = ran {
                return match e.server_error_code() {
                    Some(sqlstate) if pour.refuses(&sqlstate) && pour.shape => {
                        ProbeAnswer::Rejected { sqlstate }
                    }
                    Some(sqlstate) if pour.refuses(&sqlstate) => ProbeAnswer::Refused { sqlstate },
                    _ => stopped_after(&totals, &e, pour.shape),
                };
            }
            // A write the copy refuses is left unchecked: judging planned
            // rows is not this question (DEC-3442.12).
            for statement in &pour.then {
                if let Err(e) = self.execute(statement).await {
                    return stopped_after(&totals, &e, pour.shape);
                }
            }
            for (count, total) in pour.counts.iter().zip(totals.iter_mut()) {
                // An unreadable count is nobody having looked, never zero.
                let read = self.query(&count.sql).await.ok().and_then(|rows| {
                    rows.first()
                        .and_then(|r| r.try_get_at::<i32>(0).ok().flatten())
                });
                match read {
                    Some(n) => *total += i64::from(n),
                    None if totals.iter().any(|t| *t > 0) => {
                        return ProbeAnswer::Counted {
                            totals,
                            complete: false,
                        };
                    }
                    None => {
                        return ProbeAnswer::unchecked(format!(
                            "{} returned no readable count",
                            count.description
                        ));
                    }
                }
            }
            for statement in &pour.after {
                if let Err(e) = self.execute(statement).await {
                    return stopped_after(&totals, &e, pour.shape);
                }
            }
        }
        ProbeAnswer::Counted {
            totals,
            complete: true,
        }
    }
}

/// A stop after earlier batches counted rows that break the change: those
/// counts, read before the stop, so the plan is still refused by them, and
/// marked incomplete, since rows past the stop were never read (#3570).
/// Otherwise [`stopped`].
fn stopped_after(totals: &[i64], e: &DbError, shape: bool) -> ProbeAnswer {
    if totals.iter().any(|t| *t > 0) {
        ProbeAnswer::Counted {
            totals: totals.to_vec(),
            complete: false,
        }
    } else {
        stopped(e, shape)
    }
}

/// A pour the engine stopped with no answer about the data. Only a server
/// error's code is kept: its text may quote a stored value, through a
/// routine's message or an event trigger's created since the batches were
/// read (DECISIONS 455). An error that never reached the server, a closed
/// connection, has no code and keeps its own text.
fn stopped(e: &DbError, shape: bool) -> ProbeAnswer {
    ProbeAnswer::unchecked(match (e.server_error_code(), shape) {
        (Some(code), false) => {
            format!("the copy stopped on SQLSTATE {code}, which is not a value the change refuses")
        }
        (Some(code), true) => format!(
            "the shapes stopped on SQLSTATE {code}, which is not a refusal of the key itself"
        ),
        (None, _) => e.to_string(),
    })
}

/// What one pre-flight probe answered, by a count or by pouring the rows into
/// an empty copy (ADR-0021). Every surface that reports an answer words it
/// through one function, `deploy::execution::word` in pbps-cli, so an answer
/// added here is said the same way everywhere (#3570).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProbeAnswer {
    /// The engine refused a value, with this SQLSTATE: the change fails on a
    /// stored row. The server's text is not kept, since it quotes the value
    /// (DECISIONS 455).
    Refused { sqlstate: String },
    /// The engine refuses the statement itself, whatever rows the tables hold:
    /// a key between two columns it cannot compare, asked of empty shapes
    /// (DEC-3442.14). No stored row is named, and the server's text is not
    /// kept.
    Rejected { sqlstate: String },
    /// Nothing was learnt about the data, and why.
    Unchecked { reason: String },
    /// Each count of the probe, summed over a pour's batches. `complete` is
    /// false when a batch stopped with no answer after earlier ones counted
    /// rows that break the change: the counts are of the rows read before the
    /// stop, a lower bound, and at least one of them is non-zero (DEC-3442.3).
    Counted { totals: Vec<i64>, complete: bool },
    /// Asked of the engine at apply, on a copy the plan does not make: a pour
    /// runs the deployer's casts, so only an approved plan makes one
    /// (ADR-0021).
    AtApply,
}

impl ProbeAnswer {
    /// Nothing was learnt, for this reason.
    pub fn unchecked(reason: impl Into<String>) -> Self {
        Self::Unchecked {
            reason: reason.into(),
        }
    }
}

#[cfg(test)]
mod sqlite_conn_tests;

#[cfg(test)]
mod tests {
    use super::*;

    /// Every frame of a chain once, as a chain renderer joins them (`{:#}`).
    fn chain(error: &dyn std::error::Error) -> Vec<String> {
        let mut frames = vec![error.to_string()];
        let mut next = error.source();
        while let Some(frame) = next {
            frames.push(frame.to_string());
            next = frame.source();
        }
        frames
    }

    /// A socket failure is named once in the chain, inside `Connect`'s own
    /// text, not again as its source (#1018). Control: a `Context` over a
    /// driver error keeps both frames.
    #[test]
    fn a_connection_failure_names_its_reason_once() {
        let error = DbError::Connect {
            addr: "db.test:5432".into(),
            reason: std::io::Error::new(std::io::ErrorKind::ConnectionRefused, "refused"),
        };
        assert_eq!(chain(&error), ["cannot reach `db.test:5432`: refused"]);
        let wrapped = DbError::Driver {
            diagnostic: None,
            message: "server sentence".into(),
            code: None,
        }
        .context("guidance");
        assert_eq!(chain(&wrapped), ["guidance", "server sentence"]);
    }

    #[test]
    fn context_keeps_the_original_code_and_source_separate_from_its_message() {
        for code in [Some("42501"), Some("1088"), None] {
            let error = DbError::Driver {
                diagnostic: None,
                message: "server-only text".into(),
                code: code.map(str::to_owned),
            }
            .context("inner guidance")
            .context("outer guidance");
            assert_eq!(error.server_error_code().as_deref(), code);
            assert_eq!(error.to_string(), "outer guidance");
            let inner = std::error::Error::source(&error).unwrap();
            assert_eq!(inner.to_string(), "inner guidance");
            assert_eq!(inner.source().unwrap().to_string(), "server-only text");
        }
        let error = DbError::Refused("own refusal".into()).context("own context");
        assert_eq!(error.server_error_code(), None);
        assert_eq!(
            std::error::Error::source(&error).unwrap().to_string(),
            "own refusal"
        );
    }

    /// The conversions are what call sites rely on to stay readable
    /// (`snapshot.reason.as_deref().into()`), so each shape has to land in its
    /// own variant rather than the nearest one that compiles.
    #[test]
    fn every_bound_shape_converts_to_its_own_variant() {
        assert!(matches!(Param::from(7_i32), Param::I32(7)));
        assert!(matches!(Param::from(7_i64), Param::I64(7)));
        assert!(matches!(Param::from("dbo"), Param::Str("dbo")));
        assert!(matches!(
            Param::from(Some("abc")),
            Param::OptStr(Some("abc"))
        ));
    }

    /// A ledger entry with no git sha must reach the server as NULL, not as an
    /// empty string: `status` and the drift report both distinguish "this state
    /// was recorded outside a checkout" from "recorded at commit ''". Collapsing
    /// the two here would be invisible until someone read the ledger.
    #[test]
    fn an_absent_string_is_not_an_empty_one() {
        let absent = Param::from(None::<&str>);
        let empty = Param::from("");
        assert!(matches!(absent, Param::OptStr(None)));
        assert!(matches!(empty, Param::Str("")));
    }
}

#[cfg(test)]
mod test_support {
    include!("../tests/support/refused_endpoint.rs");
}

#[cfg(test)]
mod socket_tests {
    use std::net::SocketAddr;
    use std::time::Duration;

    use rand::SeedableRng;

    use super::*;

    /// A socket that accepts nothing and whose accept queue is full, so the
    /// kernel drops every further SYN — the same black hole the PostgreSQL live
    /// suite builds, and for the same reason: a reserved address is not one, it
    /// drops the first SYN of a run and answers `EHOSTUNREACH` for the rest.
    ///
    /// Linux-only, because this is Linux's overflow behaviour with
    /// `tcp_abort_on_overflow` at its default of 0. Windows sends an RST, which
    /// is the *refused* category, so these tests are absent there rather than
    /// asserting something the platform does not do.
    /// The listener is handed back with the queued connections: dropping it
    /// closes the port, and a closed port **refuses** instead of dropping. An
    /// earlier version of this helper let it fall out of scope, and the test
    /// that should have proved the black hole passed because the address
    /// refused quickly — a test passing for the wrong reason, caught by its
    /// sibling asserting the other category.
    #[cfg(target_os = "linux")]
    async fn black_hole() -> (
        SocketAddr,
        tokio::net::TcpListener,
        Vec<tokio::net::TcpStream>,
    ) {
        let socket = tokio::net::TcpSocket::new_v4().expect("a socket");
        socket
            .bind("127.0.0.1:0".parse().expect("an address"))
            .expect("bind");
        let listener = socket.listen(1).expect("listen");
        let addr = listener.local_addr().expect("the bound address");
        let mut queued = Vec::new();
        for _ in 0..16 {
            match tokio::time::timeout(
                Duration::from_millis(250),
                tokio::net::TcpStream::connect(addr),
            )
            .await
            {
                Ok(Ok(stream)) => queued.push(stream),
                Ok(Err(e)) => panic!("the loopback refused a connection: {e}"),
                Err(_) => break,
            }
        }
        assert!(!queued.is_empty(), "the queue was never filled");
        (addr, listener, queued)
    }

    /// An address that drops packets must not spend the whole budget: a name
    /// that resolves to several addresses is dual-stack far more often than it
    /// is broken, and reporting a reachable endpoint unreachable is refusing
    /// work against a server that is up.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_later_address_is_tried_when_an_earlier_one_drops_packets() {
        let (dead, _listener, _queued) = black_hole().await;
        let alive = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a listener");
        let good = alive.local_addr().expect("the bound address");

        let socket = connect_any("name:0", vec![dead, good], Duration::from_millis(600))
            .await
            .expect("the healthy address answers");
        assert_eq!(socket.peer_addr().expect("a peer"), good);
    }

    /// And when nothing answers, the two ways of not answering stay two. A
    /// refusal is the more specific report and outranks the clock; only when no
    /// address ever answered is it the dropped-packets case.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_refusal_outranks_the_clock_and_only_silence_is_a_timeout() {
        let (dead, _listener, _queued) = black_hole().await;
        let socket = crate::test_support::refused_endpoint();
        let refused = socket.local_addr().expect("the reserved address");

        let error = connect_any("name:0", vec![dead, refused], Duration::from_millis(600))
            .await
            .expect_err("neither address answers");
        assert!(matches!(error, DbError::Connect { .. }), "{error:?}");

        // Three of them, and the budget is the budget: it is divided as it is
        // spent, so the whole attempt is bounded however many addresses there
        // are. A full budget per address would take three times as long, and
        // `CONNECT_TIMEOUT` would stop meaning what it says.
        let budget = Duration::from_millis(300);
        let started = std::time::Instant::now();
        let error = connect_any("name:0", vec![dead, dead, dead], budget)
            .await
            .expect_err("no address answers");
        assert!(matches!(error, DbError::ConnectTimeout { .. }), "{error:?}");
        let waited = started.elapsed();
        assert!(waited < budget * 2, "the budget was not shared: {waited:?}");
    }

    /// A name that resolves to nothing is not a name that refused, and neither
    /// is one that resolves to something unreachable.
    #[tokio::test]
    async fn a_name_that_resolves_to_no_address_says_so() {
        let error = connect_any("name:0", Vec::new(), Duration::from_millis(50))
            .await
            .expect_err("there is nothing to connect to");
        assert!(matches!(error, DbError::ConnectTimeout { .. }), "{error:?}");
    }

    fn addresses(count: u8) -> Vec<SocketAddr> {
        (0..count)
            .map(|i| SocketAddr::from(([127, 0, 0, i], 5432)))
            .collect()
    }

    /// `load_balance_hosts`'s default, `Disable`, leaves resolution order
    /// alone — the shape every caller had before this issue, and the one SQL
    /// Server's `open_socket` caller still always asks for.
    #[test]
    fn disable_preserves_resolution_order() {
        let resolved = addresses(10);
        let mut rng = rand::rngs::StdRng::seed_from_u64(1);
        assert_eq!(order_addresses(resolved.clone(), false, &mut rng), resolved);
    }

    /// `Random` reorders the same addresses it was given — not a different
    /// set, and (measured against a seeded RNG rather than trusted by
    /// inspection) not always the same order it started in.
    #[test]
    fn random_reorders_the_same_addresses_it_was_given() {
        let resolved = addresses(10);
        let mut rng = rand::rngs::StdRng::seed_from_u64(1);
        let shuffled = order_addresses(resolved.clone(), true, &mut rng);

        let mut sorted_shuffled = shuffled.clone();
        sorted_shuffled.sort();
        let mut sorted_resolved = resolved.clone();
        sorted_resolved.sort();
        assert_eq!(
            sorted_shuffled, sorted_resolved,
            "a shuffle must not lose or invent an address: {shuffled:?}"
        );
        assert_ne!(
            shuffled, resolved,
            "a seeded shuffle of ten addresses that left the order unchanged \
             is not exercising the shuffle at all"
        );
    }
}
