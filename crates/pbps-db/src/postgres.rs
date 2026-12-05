//! The PostgreSQL driver, and the only file in this crate that names
//! `tokio_postgres`.
//!
//! The sibling of [`crate::mssql`], under the rule that module's header states:
//! one file per driver, and nothing outside them names either one.
//!
//! # The structural difference, and why it does not leak
//!
//! `tokio-postgres` returns a `Client` **and** a `Connection` future that
//! something must poll, where `tiberius` returns one client. So [`Conn`] owns a
//! task handle that has no counterpart on the other side. ADR-0014 §3 measured
//! that this is the one genuinely structural difference between the two drivers
//! and that it stays inside the crate: no caller of `crate::Conn` sees it, and
//! no signature changed for it.
//!
//! The task owner aborts on drop to close the transport. Dropping a
//! JoinHandle alone would detach it and keep a session alive after its owner
//! exited or its assertion timed out.

use socket2::{SockRef, TcpKeepalive};
use tokio::net::TcpStream;
use tokio_postgres::Config;
use tokio_postgres::tls::MakeTlsConnect;

use pbps_model::SessionZone;

use crate::{DbError, Param};

/// One row as this driver hands it back.
pub struct Row(tokio_postgres::Row);

/// An open PostgreSQL connection.
pub struct Conn {
    client: tokio_postgres::Client,
    /// `TimeZone` as this session started, before anything pbps sets.
    zone: SessionZone,
    /// The polled connection future. Held, not detached — see the module header.
    _driver: DriverTask,
    /// The statements [`Conn::query_reused`] keeps, by their exact text.
    reused: Recent<tokio_postgres::Statement>,
}

/// How many statements one transaction keeps. One executed catalog statement
/// of the row guard holds up to 2.3 MiB in the server, measured, so the number
/// bounds the session's memory.
const REUSED_STATEMENTS: usize = 16;

/// The values last asked for, by text, the least recently used first. A list
/// and not a map: it never holds more than [`REUSED_STATEMENTS`].
struct Recent<V>(Vec<(String, V)>);

impl<V: Clone> Recent<V> {
    fn get(&mut self, text: &str) -> Option<V> {
        let at = self.0.iter().position(|(kept, _)| kept == text)?;
        let entry = self.0.remove(at);
        let value = entry.1.clone();
        self.0.push(entry);
        Some(value)
    }

    /// For a text [`Recent::get`] did not find.
    fn insert(&mut self, text: &str, value: V) {
        if self.0.len() == REUSED_STATEMENTS {
            self.0.remove(0);
        }
        self.0.push((text.to_owned(), value));
    }

    fn clear(&mut self) {
        self.0.clear();
    }
}

pub(crate) struct PreparedQuery {
    statement: tokio_postgres::Statement,
    pub(crate) columns: Vec<crate::query::QueryColumn>,
}

impl PreparedQuery {
    pub(crate) fn parameter_type_ids(&self) -> impl Iterator<Item = u32> + '_ {
        self.statement.params().iter().map(|t| t.oid())
    }

    pub(crate) fn type_ids(&self) -> impl Iterator<Item = u32> + '_ {
        self.statement.columns().iter().map(|c| c.type_().oid())
    }
}

// Abort also on cancellation: dropping a JoinHandle alone detaches the socket
// task, which could otherwise keep a timed-out assertion running server-side.
struct DriverTask(tokio::task::JoinHandle<()>);

impl Drop for DriverTask {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// The `TimeZone` a fresh session got: server, then database, then role
/// setting, then the connection's startup options (DEC-1916.1).
///
/// Read on connect, before any pin, because the pins are plain `SET`s that
/// outlive their transaction: after the first one this session reports the
/// pinned zone and not its own. `SHOW` and not `current_setting`, so nothing a
/// schema user created is on the way before the path is pinned.
async fn fresh_zone(client: &tokio_postgres::Client) -> Result<SessionZone, DbError> {
    #[cfg(feature = "test-request-count")]
    crate::request_count::record();
    let rows = client.simple_query("SHOW TimeZone").await?;
    let answer = rows.iter().find_map(|m| {
        if let tokio_postgres::SimpleQueryMessage::Row(row) = m {
            Some(row.get(0))
        } else {
            None
        }
    });
    // Absent and unreadable are not "UTC".
    let Some(Some(text)) = answer else {
        return Err(DbError::BadRow(
            "`SHOW TimeZone` returned no value".to_owned(),
        ));
    };
    SessionZone::new(text).map_err(|e| {
        DbError::BadRow(format!(
            "`SHOW TimeZone` answered something that is not a zone: {e}"
        ))
    })
}

/// The oldest PostgreSQL release pbps supports, as `server_version_num`
/// spells it: the lowest release CI qualifies (DEC-2151.1). Lowering it takes
/// that release's CI cell first (#2152).
pub(crate) const MINIMUM_SERVER_VERSION_NUM: i32 = 160_000;

/// [`MINIMUM_SERVER_VERSION_NUM`] as an operator would name it.
const MINIMUM_SERVER_VERSION: &str = "16";

/// A `server_version_num` as the release it is: `100021` is 10.21, and before
/// 10 the number had three parts, so `90624` is 9.6.24.
fn version_name(num: i32) -> String {
    if num >= 100_000 {
        format!("{}.{}", num / 10_000, num % 10_000)
    } else {
        format!("{}.{}.{}", num / 10_000, num / 100 % 100, num % 100)
    }
}

/// Refuses a release older than [`MINIMUM_SERVER_VERSION_NUM`] by name
/// (DEC-2151.1). `SHOW` for the reason [`fresh_zone`] gives, before anything
/// else is asked of the session.
async fn require_supported_server(client: &tokio_postgres::Client) -> Result<(), DbError> {
    #[cfg(feature = "test-request-count")]
    crate::request_count::record();
    let rows = client.simple_query("SHOW server_version_num").await?;
    let answer = rows.iter().find_map(|m| {
        if let tokio_postgres::SimpleQueryMessage::Row(row) = m {
            Some(row.get(0))
        } else {
            None
        }
    });
    supported(version_num(answer)?)
}

/// The number `SHOW server_version_num` answered. Absent and unreadable are
/// errors, never a release that passes.
fn version_num(answer: Option<Option<&str>>) -> Result<i32, DbError> {
    let Some(Some(text)) = answer else {
        return Err(DbError::BadRow(
            "`SHOW server_version_num` returned no value".to_owned(),
        ));
    };
    text.parse().map_err(|_| {
        DbError::BadRow(
            "`SHOW server_version_num` answered something that is not a number".to_owned(),
        )
    })
}

/// [`require_supported_server`]'s judgement on the number it read.
fn supported(num: i32) -> Result<(), DbError> {
    if num < MINIMUM_SERVER_VERSION_NUM {
        return Err(DbError::UnsupportedServer {
            engine: "PostgreSQL",
            found: version_name(num),
            minimum: MINIMUM_SERVER_VERSION,
        });
    }
    Ok(())
}

impl From<tokio_postgres::Error> for DbError {
    /// The driver's error, flattened to text and a SQLSTATE.
    ///
    /// `42P01` has a letter in it, which is why the seam carries the code as
    /// text: an `Option<u32>` here was a T-SQL shape under a neutral name
    /// (ADR-0014 §1, DECISIONS 193).
    ///
    /// The text is not `e.to_string()`. **Measured**: `tokio_postgres::Error`'s
    /// `Display` keeps the server's own sentence in the error's *source*, not
    /// in its message — for a server-side failure it renders the literal `db
    /// error`, five characters wearing the clothes of a real answer while the
    /// SQLSTATE beside it is the only thing still true (issue #167). What the
    /// server actually said is behind [`tokio_postgres::Error::as_db_error`],
    /// which is `None` exactly when the failure never reached the server — a
    /// closed connection, a broken handshake — and `e.to_string()` already
    /// carries its own text for those (`"connection closed"`, and so on), so
    /// the fallback is unchanged (DECISIONS 454).
    fn from(e: tokio_postgres::Error) -> Self {
        let message = e
            .as_db_error()
            .map(server_error_message)
            .unwrap_or_else(|| e.to_string());
        DbError::Driver {
            diagnostic: e.as_db_error().map(|db| {
                Box::new(crate::DriverDiagnostic {
                    primary: db.message().to_owned(),
                    schema: db.schema().map(str::to_owned),
                    table: db.table().map(str::to_owned),
                    column: db.column().map(str::to_owned),
                    datatype: db.datatype().map(str::to_owned),
                    constraint: db.constraint().map(str::to_owned),
                    position: db.position().map(|p| match p {
                        tokio_postgres::error::ErrorPosition::Original(p) => {
                            crate::ErrorPosition::Original(*p)
                        }
                        tokio_postgres::error::ErrorPosition::Internal { position, query } => {
                            crate::ErrorPosition::Internal {
                                position: *position,
                                query: query.clone(),
                            }
                        }
                    }),
                })
            }),
            code: e.code().map(|c| c.code().to_owned()),
            message,
        }
    }
}

/// Renders a server-side PostgreSQL error's message and object identifiers —
/// never `detail()`, `hint()` or `where_()`, which is not the one-line
/// `Display` on `tokio_postgres::error::DbError` that `psql` imitates, and
/// deliberately less than it.
///
/// A first draft of this fix folded `detail()`, `hint()` and `where_()` in
/// too, each under its own label, on the reasoning that they are diagnostic
/// text the server already composed. Ready-phase review of PR #464 caught
/// what that reasoning missed: these three are not the server's *sentence* —
/// they are one of the ways the server hands back **data**, and this
/// function's caller writes its return value to two places that are supposed
/// to hold nothing but the tool's own diagnosis: `crates/pbps-cli/src/
/// main.rs` prints it to stderr, which reaches CI logs, and
/// `failed_apply_snapshot` in `crates/pbps-cli/src/deploy.rs` records it in
/// the ledger's `reason` column — durably, in the audited history this
/// project exists to keep trustworthy.
///
/// **Measured** on 18.6, each of the three can carry values a deployer
/// declared nowhere and this tool has no license to persist:
///
/// - `detail()` is *for* data — `"Key (email)=(alice@example.com) already
///   exists."`, `"Failing row contains (null)."` — that is its entire
///   purpose, not an edge case of it.
/// - `hint()` is free text a user's own PL/pgSQL can set to anything:
///   `RAISE EXCEPTION '...' USING HINT = format('the offending value was
///   %s', v)` renders as `HINT:  the offending value was
///   alice@example.com`, and nothing server-side stops a data trigger this
///   tool's own guard exists to police (`crates/pbps-pg/src/
///   data_triggers.rs`) from doing exactly that.
/// - `where_()` is not only the safe-looking call stack the [`Conn`]-level
///   test suite first measured (`"PL/pgSQL function f() line 3 at
///   RAISE"`): a statement that fails *inside* a function carries the
///   statement's own text with its literals in it —
///   `CONTEXT:  SQL statement "INSERT INTO t VALUES ('secret')"` — and this
///   seam holds no SQL grammar to tell that line apart from a bare call-stack
///   frame (constraint 9; the same reason `data_triggers.rs` parses no SQL
///   either). A field this crate cannot classify is not one it can partially
///   trust.
///
/// The object identifiers below stay: schema, table, column, data type and
/// constraint are names PostgreSQL itself declared as identifiers, never
/// values, and `message()`'s own quoting already treats them the same way —
/// asserting `column "email"` is not a step more dangerous than the message
/// that already said `null value in column "email"` (DECISIONS 454).
fn server_error_message(db: &tokio_postgres::error::DbError) -> String {
    let mut message = db.message().to_owned();
    let identifiers: Vec<String> = [
        db.schema().map(|v| format!("schema \"{v}\"")),
        db.table().map(|v| format!("table \"{v}\"")),
        db.column().map(|v| format!("column \"{v}\"")),
        db.datatype().map(|v| format!("type \"{v}\"")),
        db.constraint().map(|v| format!("constraint \"{v}\"")),
    ]
    .into_iter()
    .flatten()
    .collect();
    if !identifiers.is_empty() {
        message.push_str("\nOBJECT: ");
        message.push_str(&identifiers.join(", "));
    }
    message
}

impl Conn {
    /// Connects using a libpq connection string or a `postgres://` URL — the
    /// two forms every PostgreSQL tool already asks for, for the same reason
    /// the SQL Server side takes an ADO.NET string: users paste what they have.
    ///
    /// The three connection failures stay three. A malformed string, a refused
    /// socket and a firewall that drops packets need three different fixes and
    /// the CLI's diagnostics say which; a first draft of ADR-0014's spike
    /// folded the timeout into `BadConnectionString`, so a target that silently
    /// dropped the connection for thirty seconds would have been reported as a
    /// typo, and review caught it.
    pub(crate) async fn connect(connection_string: &str) -> Result<Self, DbError> {
        Self::connect_as(connection_string, cfg!(target_os = "linux")).await
    }

    /// [`connect`] with `application_name` as a startup parameter, which
    /// `DISCARD ALL` does not clear (#2410). The string's own name loses.
    pub(crate) async fn connect_named(
        connection_string: &str,
        application_name: &str,
    ) -> Result<Self, DbError> {
        let (mut config, defaulted) = Self::parse(connection_string)?;
        config.application_name(application_name);
        Self::connect_config(config, cfg!(target_os = "linux"), defaulted).await
    }

    /// [`connect`]'s body, taking the platform as a parameter rather than
    /// reading `cfg!(target_os = "linux")` itself.
    ///
    /// The one thing this connection string's disposition depends on that
    /// `endpoint`'s own refusals do not is which platform is running it —
    /// and a test that can only observe that by actually running on the
    /// other platform cannot pin the *ordering* this function promises:
    /// that `tcp_user_timeout` is refused before `open_socket` runs, not
    /// discovered after (review of issue #113 on PR #346). Passing
    /// `is_linux` through lets a test simulate either platform here, the
    /// same reason [`tcp_user_timeout_disposition`] takes it as a
    /// parameter rather than being `#[cfg]`-gated itself.
    async fn connect_as(connection_string: &str, is_linux: bool) -> Result<Self, DbError> {
        let (config, defaulted) = Self::parse(connection_string)?;
        // Whether to explain a TLS failure is decided where the failure still
        // says what it was, inside `connect_config` (#829).
        Self::connect_config(config, is_linux, defaulted).await
    }

    /// [`connect`] to `database` on the same server, as `login` when given:
    /// the string supplies the endpoint and the TLS it asked for, the caller
    /// the database and credentials it created, and a new login none of the
    /// string's startup `options`. The resolver reaches its run-owned
    /// scratch database this way, so a
    /// scratch server behind TLS stays behind it (#1672).
    pub(crate) async fn connect_with(
        connection_string: &str,
        database: &str,
        login: Option<(&str, &str)>,
    ) -> Result<Self, DbError> {
        let (mut config, defaulted) = Self::parse(connection_string)?;
        config.dbname(database);
        if let Some((user, password)) = login {
            // The string's startup `options` are the operator's session
            // settings for its own login (`-c role=...`, a path, a timeout).
            // Carried over, they would refuse or reshape a login the caller
            // created, which gets the settings the caller gives it instead
            // (#1678 review). An empty value sends no setting.
            config.user(user).password(password).options("");
        }
        Self::connect_config(config, cfg!(target_os = "linux"), defaulted).await
    }

    /// The parsed string, and whether it named no `sslmode` — the TLS then
    /// required is pbps's choice, and a failure of it is explained (#829).
    fn parse(connection_string: &str) -> Result<(Config, bool), DbError> {
        let mut config: Config = connection_string
            .parse()
            .map_err(|e: tokio_postgres::Error| DbError::BadConnectionString(e.to_string()))?;
        // A string that names no `sslmode` gets verified TLS, not the driver's
        // `prefer`. `prefer` accepts a server's "N" to the SSL request and
        // carries on in cleartext, so anything that can answer on the port
        // could ask for a cleartext password and be sent the deployment
        // credential (#311). `require` through this crate's rustls connector
        // verifies the chain against the host's trust store and the host
        // name, so the default is the authenticated one; an insecure mode is
        // still available, but only by writing it (DECISIONS 543).
        let defaulted = !names_ssl_mode(connection_string);
        if defaulted {
            config.ssl_mode(tokio_postgres::config::SslMode::Require);
        }
        Ok((config, defaulted))
    }

    /// `defaulted` is whether the string named no `sslmode`, so the TLS this
    /// connection requires was pbps's choice and a failure of it is explained
    /// (#829).
    async fn connect_config(
        mut config: Config,
        is_linux: bool,
        defaulted: bool,
    ) -> Result<Self, DbError> {
        if config.get_application_name().is_none() {
            config.application_name(crate::session_application_name());
        }
        let (host, port) = endpoint(&config)?;
        let addr = format!("{host}:{port}");
        let budget = connect_budget(&config)?;
        let shuffle = wants_random_order(&config);
        // `tcp_user_timeout` is the one of the seven socket-tuning parameters
        // whose disposition depends on the platform this binary runs on, not
        // on anything `open_socket` could discover — so its refusal belongs
        // beside `endpoint`'s own `hostaddr`/multi-host/Unix-socket refusals,
        // before any socket opens, not inside `apply_socket_options` after
        // one already has. A connection string this build will not accept
        // must be refused without a network round trip, and certainly
        // without waiting out `budget` first to learn the endpoint is also
        // unreachable — a review finding on PR #346 caught this landing
        // after `open_socket` in an earlier draft (DECISIONS 434).
        let tcp_user_timeout =
            tcp_user_timeout_disposition(is_linux, config.get_tcp_user_timeout().copied())?;

        // Opening the socket here rather than letting the driver do it is what
        // keeps `Connect` and `ConnectTimeout` apart: the driver opens the
        // socket inside its own `connect` and wraps the `io::Error` in its
        // error type, and the seam wants that error by value (ADR-0014 §3).
        // How it is opened is [`crate::open_socket`]'s, shared with the other
        // driver: every address the name resolves to gets a chance inside the
        // one budget — `budget` rather than `pbps_db::CONNECT_TIMEOUT` bare,
        // because `connect_timeout` may have asked for less than that ceiling
        // (see `connect_budget`), and `shuffle` because `load_balance_hosts
        // =random` reorders this same resolved list rather than touching a
        // socket option (issue #113).
        let tcp = crate::open_socket(&addr, budget, shuffle).await?;
        tcp.set_nodelay(true)
            .map_err(|reason| DbError::Connect { addr, reason })?;
        // `addr` was just moved above (see the note on `require_session`
        // below), so this and every later error in `connect` names the
        // endpoint through a freshly built string instead.
        //
        // Keepalive and `tcp_user_timeout` land here — after `open_socket`,
        // before `connect_raw` — because `connect_raw` hands the socket
        // straight to the PostgreSQL handshake and never asks it anything
        // socket-level; `Config::connect`'s own `connect_socket` is the one
        // place that does, and this seam does not call it (issue #113).
        apply_socket_options(&tcp, &config, tcp_user_timeout, &format!("{host}:{port}"))?;

        // `connect_raw`, not `connect`: the driver's own `connect` opens the
        // socket, and then the three failures above collapse into its error
        // type. The price is making the TLS connector by hand, which is also
        // where the host name for SNI is supplied — the socket is already
        // open, so nothing else would tell it which certificate to expect.
        //
        // Two branches, because a connection that has turned TLS off must not
        // depend on a TLS stack: building one reads the host's trust store, and
        // a host with none — a minimal image, which is what SPEC §11.3's single
        // binary is for — would have had `sslmode=disable` refused over
        // certificates it was never going to look at.
        let (client, driver) = if wants_tls(&config) {
            let mut maker = tls(&config)?;
            let connector = MakeTlsConnect::<TcpStream>::make_tls_connect(&mut maker, &host)
                .map_err(|e| {
                    DbError::BadConnectionString(format!("`{host}` is not a TLS host: {e}"))
                })?;
            let (client, connection) = config
                .connect_raw(tcp, connector)
                .await
                .map_err(|e| tls_connect_error(e, defaulted))?;
            (client, hold(connection))
        } else {
            let (client, connection) = config.connect_raw(tcp, tokio_postgres::NoTls).await?;
            (client, hold(connection))
        };
        require_supported_server(&client).await?;
        let zone = fresh_zone(&client).await?;
        let mut conn = Self {
            client,
            zone,
            _driver: driver,
            reused: Recent(Vec::new()),
        };
        // The endpoint is spelled again rather than kept: `addr` is moved into
        // whichever of the two connect errors above fires.
        conn.require_session(config.get_target_session_attrs(), &format!("{host}:{port}"))
            .await?;
        conn.pin_search_path().await?;
        Ok(conn)
    }

    /// The session's `TimeZone` as it was before pbps set anything: the zone
    /// an offset-less date/time value is read in on this target (DEC-1916.1).
    pub(crate) fn zone(&self) -> &SessionZone {
        &self.zone
    }

    /// Empties the session's `search_path` before pbps asks anything.
    ///
    /// pbps's own SQL runs as the deployer, and an operator whose argument
    /// types match exactly is chosen over a built-in that needs a cast or
    /// takes a polymorphic argument, even with `pg_catalog` searched first.
    /// Measured on 16 and 18: a `CREATE OPERATOR public.= (oid, regclass)`
    /// is what `oid = 'x'::regclass` calls on the default path, and so are an
    /// `=(oid, integer)` for `conparentid = 0` and a `||(text, name)` for
    /// `'x' || relname`. Anyone who may create in a schema on the path could
    /// run code with the deployer's rights. On an empty path only
    /// `pg_catalog` is searched for operators and functions, so none of them
    /// can be reached, whatever the statement spells (DEC-1564.1).
    ///
    /// Here, on every connection, rather than at the reads that need it: a
    /// caller that forgets is the bug back, and the reads are many. A plain
    /// `SET` and not a startup option, because a pooler may refuse or drop
    /// `options`; so `RESET` would return to the role's path, and the
    /// emitter's scopes end on this setting instead.
    async fn pin_search_path(&mut self) -> Result<(), DbError> {
        self.execute("SET search_path = ''").await
    }

    /// Enforces `target_session_attrs`, which `connect_raw` does not.
    ///
    /// `Config::connect` runs this probe itself, *after* the handshake; this
    /// seam calls `connect_raw` — which is what keeps the three connection
    /// failures three — and inherits none of it. Dropping the constraint
    /// silently would point DDL at a primary the connection string excluded.
    ///
    /// Reproduced rather than refused: `target_session_attrs=read-write` is an
    /// ordinary thing to write in front of a replica set, and refusing it would
    /// refuse a string that works. `SHOW transaction_read_only` is the question
    /// the driver asks and the one libpq asks.
    ///
    /// The only other thing `Config::connect` does past `connect_raw` is record
    /// a socket config for `CancelToken`. Nothing here cancels a query and no
    /// token is ever built, so there is nothing to reproduce.
    async fn require_session(
        &mut self,
        wanted: tokio_postgres::config::TargetSessionAttrs,
        addr: &str,
    ) -> Result<(), DbError> {
        use tokio_postgres::config::TargetSessionAttrs;

        if wanted == TargetSessionAttrs::Any {
            return Ok(());
        }
        // `if` rather than `match`: the enum is `#[non_exhaustive]`, so a match
        // needs a wildcard arm, and a wildcard over a foreign enum is the
        // shape `wildcard_enum_match_arm` exists to refuse.
        let wanted_read_only = if wanted == TargetSessionAttrs::ReadOnly {
            true
        } else if wanted == TargetSessionAttrs::ReadWrite {
            false
        } else {
            // A value a later driver added, which this seam has never checked.
            // An unchecked constraint must not read as a satisfied one.
            return Err(DbError::BadConnectionString(format!(
                "`target_session_attrs` is set to {wanted:?}, which this build \
                 does not know how to check"
            )));
        };
        let rows = self.query("SHOW transaction_read_only").await?;
        let answer = rows.first().map(|r| r.str_at(0)).transpose()?.flatten();
        let read_only = match answer {
            Some("on") => true,
            Some("off") => false,
            // Absent, empty and unreadable are three different things, and none
            // of them is "the session is acceptable".
            Some(other) => {
                return Err(DbError::BadRow(format!(
                    "`SHOW transaction_read_only` answered `{other}`, which is \
                     neither `on` nor `off`"
                )));
            }
            None => {
                return Err(DbError::BadRow(
                    "`SHOW transaction_read_only` returned no row".to_owned(),
                ));
            }
        };
        if read_only == wanted_read_only {
            return Ok(());
        }
        let name = |read_only: bool| if read_only { "read-only" } else { "read-write" };
        Err(DbError::WrongSession {
            addr: addr.to_owned(),
            wanted: name(wanted_read_only),
            found: name(read_only),
        })
    }

    /// Runs one query with no parameters and returns every row.
    ///
    /// `query`, not `simple_query`: the simple protocol hands back every value
    /// as text and a `SimpleQueryRow`, which is a second row type with a second
    /// set of conversions. One statement through the extended protocol keeps
    /// [`Row`] the only row this driver produces, and an introspection query is
    /// one statement.
    pub(crate) async fn query(&mut self, sql: &str) -> Result<Vec<Row>, DbError> {
        #[cfg(feature = "test-request-count")]
        {
            crate::request_count::record();
            crate::request_count::record_parse();
        }
        Ok(self
            .client
            .query(sql, &[])
            .await?
            .into_iter()
            .map(Row)
            .collect())
    }

    /// [`Conn::query`], keeping the server's statement for the next call that
    /// sends the same text, until the transaction ends.
    ///
    /// The statement is executed on every call; only its parse is kept. A
    /// failure is returned as it is, a statement the server no longer holds
    /// included: inside a transaction the failed command has already aborted
    /// it, so no retry could run.
    pub(crate) async fn query_reused(&mut self, sql: &str) -> Result<Vec<Row>, DbError> {
        #[cfg(feature = "test-request-count")]
        crate::request_count::record();
        let statement = match self.reused.get(sql) {
            Some(statement) => statement,
            None => {
                #[cfg(feature = "test-request-count")]
                crate::request_count::record_parse();
                let statement = self.client.prepare(sql).await?;
                self.reused.insert(sql, statement.clone());
                statement
            }
        };
        Ok(self
            .client
            .query(&statement, &[])
            .await?
            .into_iter()
            .map(Row)
            .collect())
    }

    /// Ends the lifetime of what [`Conn::query_reused`] kept. Within one
    /// transaction a pooler cannot move the session, and no `DISCARD ALL` or
    /// reconnect can come between two calls, so nothing has to recover from a
    /// statement that is gone.
    pub(crate) fn forget_reused(&mut self) {
        self.reused.clear();
    }

    pub(crate) async fn prepare_query(&mut self, sql: &str) -> Result<PreparedQuery, DbError> {
        #[cfg(feature = "test-request-count")]
        crate::request_count::record_parse();
        // Describe exactly the original statement, including zero-row metadata.
        // The extended protocol refuses multiple statements with 42601.
        let statement = self.client.prepare(sql).await?;
        let columns = statement
            .columns()
            .iter()
            .map(|c| crate::query::QueryColumn {
                name: c.name().to_owned(),
                type_name: format!("{}.{}", c.type_().schema(), c.type_().name()),
            })
            .collect();
        Ok(PreparedQuery { statement, columns })
    }

    pub(crate) async fn query_prepared_bounded(
        &mut self,
        prepared: PreparedQuery,
        timeout: std::time::Duration,
    ) -> Result<crate::query::QueryEvidence, DbError> {
        match tokio::time::timeout(timeout, self.read_bounded(prepared)).await {
            Ok(result) => result,
            Err(_) => {
                self._driver.0.abort();
                Err(DbError::Refused("assertion query driver timeout".into()))
            }
        }
    }

    async fn read_bounded(
        &mut self,
        prepared: PreparedQuery,
    ) -> Result<crate::query::QueryEvidence, DbError> {
        use crate::query::{MAX_BYTES, QueryEvidence};
        use futures_util::TryStreamExt;
        let mut evidence = QueryEvidence {
            columns: prepared.columns,
            rows: Vec::new(),
            truncated: false,
        };
        let stream = self
            .client
            .query_raw(&prepared.statement, std::iter::empty::<&str>())
            .await?;
        let mut stream = std::pin::pin!(stream);
        let mut remaining = MAX_BYTES;
        while let Some(row) = stream.try_next().await? {
            let cells = (0..row.len())
                .map(|i| render_cell(&row, i, &mut remaining))
                .collect();
            evidence.rows.push(cells);
            if evidence.at_limit(remaining) {
                evidence.truncated = true;
                // Closing avoids draining an unbounded stream, and prevents
                // queued postchecks from running behind an unfinished query.
                self._driver.0.abort();
                break;
            }
        }
        Ok(evidence)
    }

    /// Runs one batch of statements and discards any results.
    ///
    /// `batch_execute` is the analogue of the other driver's `simple_query`
    /// (ADR-0014's seam table): DDL is sent as a batch exactly the way the
    /// emitter framed it, with no parameter machinery in the way.
    pub(crate) async fn execute(&mut self, sql: &str) -> Result<(), DbError> {
        #[cfg(feature = "test-request-count")]
        crate::request_count::record();
        self.client.batch_execute(sql).await?;
        Ok(())
    }

    pub(crate) async fn query_with(
        &mut self,
        sql: &str,
        params: &[Param<'_>],
    ) -> Result<Vec<Row>, DbError> {
        #[cfg(feature = "test-request-count")]
        {
            crate::request_count::record();
            crate::request_count::record_parse();
        }
        let bound = bind(params);
        let refs: Vec<&(dyn tokio_postgres::types::ToSql + Sync)> = bound
            .iter()
            .map(|value| value.as_ref() as &(dyn tokio_postgres::types::ToSql + Sync))
            .collect();
        Ok(self
            .client
            .query(sql, &refs)
            .await?
            .into_iter()
            .map(Row)
            .collect())
    }

    pub(crate) async fn execute_with(
        &mut self,
        sql: &str,
        params: &[Param<'_>],
    ) -> Result<u64, DbError> {
        #[cfg(feature = "test-request-count")]
        {
            crate::request_count::record();
            crate::request_count::record_parse();
        }
        let bound = bind(params);
        let refs: Vec<&(dyn tokio_postgres::types::ToSql + Sync)> = bound
            .iter()
            .map(|value| value.as_ref() as &(dyn tokio_postgres::types::ToSql + Sync))
            .collect();
        Ok(self.client.execute(sql, &refs).await?)
    }
}

/// The one TCP endpoint this seam will dial, or a refusal that names why it
/// will not dial anything.
///
/// From the parsed `Config`'s host and port lists rather than from one string,
/// which is the same dialect knowledge that puts parsing behind `connect`
/// (ADR-0014 §3).
///
/// A `Result`, and that is a correction. This used to fall back to `localhost`
/// for anything it did not recognise, with a comment claiming the connection
/// would then "fail to connect saying so". It would not: `localhost:5432` is
/// exactly where a machine configured with a Unix socket keeps a real server,
/// so the fallback reached a different endpoint under a different
/// authentication method and reported **success**. "This endpoint" and "some
/// endpoint" are two different things, and a guess is not one of them.
fn endpoint(config: &Config) -> Result<(String, u16), DbError> {
    // `hostaddr` is what the driver would dial, leaving `host` for TLS and for
    // the error text. This seam opens the socket itself, so honouring one and
    // not the other would dial a server the diagnostics do not name.
    if !config.get_hostaddrs().is_empty() {
        return Err(DbError::BadConnectionString(
            "`hostaddr` is not supported: pbps opens the socket itself, so the \
             address it dials has to be the one its errors name and TLS verifies \
             against. Give `host` alone."
                .to_owned(),
        ));
    }
    let hosts = config.get_hosts();
    if hosts.len() > 1 {
        return Err(DbError::BadConnectionString(format!(
            "this connection string names {} hosts; pbps connects to exactly one. \
             Trying them in turn is the driver's own failover, and this seam opens \
             the socket itself so that a refused connection and a dropped one stay \
             two different errors. Name one host.",
            hosts.len()
        )));
    }
    let Some(host) = hosts.first() else {
        return Err(DbError::BadConnectionString(
            "this connection string names no host".to_owned(),
        ));
    };
    // A `match` with a `cfg`-gated arm rather than an `if let`: `Host::Unix`
    // exists only on Unix, so an `if let Host::Tcp(_)` is irrefutable on
    // Windows — a warning there and nowhere else, under a CI that denies them.
    // This shape is exhaustive on both platforms and wildcards on neither.
    let name = match host {
        tokio_postgres::config::Host::Tcp(name) => name.clone(),
        #[cfg(unix)]
        tokio_postgres::config::Host::Unix(path) => {
            return Err(DbError::BadConnectionString(format!(
                "the Unix socket `{}` cannot be used: pbps opens a `TcpStream` \
                 itself, so that a refused connection and a firewall that drops \
                 packets stay two different errors. Give `host=<name>` and a TCP \
                 port.",
                path.display()
            )));
        }
    };
    // The driver's own path refuses a port list that does not line up with the
    // host list, so taking the first of several would turn a string it calls
    // malformed into a connection to whichever one came first.
    let ports = config.get_ports();
    if ports.len() > 1 {
        return Err(DbError::BadConnectionString(format!(
            "this connection string names one host and {} ports. The driver \
             refuses that, because a port list has to line up with a host list, \
             and taking the first would connect somewhere the string did not \
             unambiguously name.",
            ports.len()
        )));
    }
    let port = ports.first().copied().unwrap_or(5432);
    Ok((name, port))
}

/// The socket budget this connection string asks for, bounded by
/// [`crate::CONNECT_TIMEOUT`].
///
/// `CONNECT_TIMEOUT`'s own doc comment calls it "short enough that a pipeline
/// blocked by a firewall reports it while someone is still watching" — a
/// ceiling pbps enforces for its own reason, not a default the connection
/// string is free to raise. A smaller request is honoured, because it serves
/// that same reason even better: a pipeline behind a dropped connection learns
/// sooner. A larger one is refused by name, with the ceiling named in the
/// message, rather than silently capped — silent capping is exactly the shape
/// issue #113 exists to remove, applied to the one parameter that already had
/// a value here before the string was read.
fn connect_budget(config: &Config) -> Result<std::time::Duration, DbError> {
    match config.get_connect_timeout() {
        Some(requested) if *requested > crate::CONNECT_TIMEOUT => {
            Err(DbError::BadConnectionString(format!(
                "`connect_timeout={}` is longer than the {}s pbps waits for a \
                 TCP connection before giving up. That bound exists so a \
                 pipeline behind a dropped connection reports it while someone \
                 is still watching, and honouring a longer request would give \
                 that up silently. Ask for {}s or less.",
                requested.as_secs(),
                crate::CONNECT_TIMEOUT.as_secs(),
                crate::CONNECT_TIMEOUT.as_secs(),
            )))
        }
        // Whole seconds only, and `connect_timeout=0` or a negative value
        // never reaches this arm: `tokio_postgres::Config`'s own string parser
        // only calls its `connect_timeout` setter for a value greater than
        // zero, so `get_connect_timeout()` already reads `None` for either —
        // the same "unset" this function's `None` arm returns
        // `CONNECT_TIMEOUT` for. Nothing here needs to re-enforce that floor.
        Some(requested) => Ok(*requested),
        None => Ok(crate::CONNECT_TIMEOUT),
    }
}

/// Whether `load_balance_hosts` asks for the resolved addresses to be tried
/// in a random order rather than resolution order.
///
/// The one connection-string setting this seam turns into an address-ordering
/// choice rather than a socket option — see [`crate::open_socket`]'s
/// `shuffle` parameter, which this feeds.
fn wants_random_order(config: &Config) -> bool {
    config.get_load_balance_hosts() == tokio_postgres::config::LoadBalanceHosts::Random
}

/// The keepalive settings this connection string asks for, or `None` when
/// `keepalives=0` turns keepalive off and there is nothing to set.
///
/// Read from `Config`'s own accessors rather than through `tokio-postgres`'s
/// private `KeepaliveConfig`, but built the same way its `connect_socket`
/// builds one: `keepalives_idle` always has a value (2h by default), so it is
/// applied unconditionally once keepalive is on — there is no "the string
/// left it unset" to preserve, because the accessor cannot tell that case
/// apart from the default either. `keepalives_interval` and
/// `keepalives_retries` default to `None` and are applied only when the
/// string set them. The `#[cfg]` exclusions are copied from
/// `tokio-postgres`'s own `keepalive.rs` rather than invented — a platform set
/// either wider or narrower than the driver's would stop being parity with it.
fn keepalive_settings(config: &Config) -> Option<TcpKeepalive> {
    if !config.get_keepalives() {
        return None;
    }
    let mut keepalive = TcpKeepalive::new().with_time(config.get_keepalives_idle());

    #[cfg(not(any(
        target_os = "aix",
        target_os = "redox",
        target_os = "solaris",
        target_os = "openbsd"
    )))]
    if let Some(interval) = config.get_keepalives_interval() {
        keepalive = keepalive.with_interval(interval);
    }

    #[cfg(not(any(
        target_os = "aix",
        target_os = "redox",
        target_os = "solaris",
        target_os = "windows",
        target_os = "openbsd"
    )))]
    if let Some(retries) = config.get_keepalives_retries() {
        keepalive = keepalive.with_retries(retries);
    }

    Some(keepalive)
}

/// Whether `tcp_user_timeout` is honoured, refused by name, or asked for
/// nothing at all.
///
/// A pure function of `is_linux` rather than a bare `#[cfg]`, so the refusal
/// branch is exercised by a unit test on every platform CI runs it on and not
/// only the ones the real `#[cfg(target_os = "linux")]` at each call site
/// would otherwise compile it out of.
///
/// `TCP_USER_TIMEOUT` genuinely does not exist outside Linux — the same
/// narrower gate `tokio-postgres`'s own `connect_socket.rs` uses for it,
/// narrower than `socket2`'s own (which also allows Android, Fuchsia and
/// Cygwin). Refusing a request for it elsewhere by name, instead of silently
/// dropping it, is what issue #113 is about: this is the one of the seven
/// parameters where "honour here, refuse there" is coherent, because the
/// thing missing on the other platforms is the OS feature itself, not pbps's
/// support for it.
fn tcp_user_timeout_disposition(
    is_linux: bool,
    requested: Option<std::time::Duration>,
) -> Result<Option<std::time::Duration>, DbError> {
    match (is_linux, requested) {
        (true, requested) => Ok(requested),
        (false, None) => Ok(None),
        (false, Some(_)) => Err(DbError::BadConnectionString(
            "`tcp_user_timeout` sets `TCP_USER_TIMEOUT`, a Linux-only socket \
             option, and this build is not on Linux, so it cannot be \
             honoured. Remove it from the connection string."
                .to_owned(),
        )),
    }
}

/// Applies the socket-level settings `Config::connect` would have applied
/// through its own `connect_socket` — keepalive and `tcp_user_timeout` — and
/// which this seam's `connect_raw` call never reaches, because it is handed
/// an already-open socket instead of opening one itself (see the module
/// header and ADR-0014 §3).
///
/// Takes `&TcpStream` rather than ownership and runs between `open_socket`
/// and `connect_raw` — the same shape `set_nodelay` already uses a few lines
/// up, for the same reason: these are properties of the socket, not of the
/// PostgreSQL session that has not started yet.
///
/// `tcp_user_timeout` arrives already resolved by `connect`'s own call to
/// [`tcp_user_timeout_disposition`], made before `open_socket` so an
/// unsupported request is refused before any I/O rather than discovered
/// here, after a socket this function is now holding open (review of issue
/// #113 on PR #346). `Some` on a platform that cannot honour it would mean
/// `connect` let a refusal through, not something this function should try
/// to paper over.
fn apply_socket_options(
    tcp: &TcpStream,
    config: &Config,
    tcp_user_timeout: Option<std::time::Duration>,
    addr: &str,
) -> Result<(), DbError> {
    let sock = SockRef::from(tcp);

    if let Some(keepalive) = keepalive_settings(config) {
        sock.set_tcp_keepalive(&keepalive)
            .map_err(|reason| DbError::Connect {
                addr: addr.to_owned(),
                reason,
            })?;
    }

    if let Some(timeout) = tcp_user_timeout {
        #[cfg(target_os = "linux")]
        sock.set_tcp_user_timeout(Some(timeout))
            .map_err(|reason| DbError::Connect {
                addr: addr.to_owned(),
                reason,
            })?;
        #[cfg(not(target_os = "linux"))]
        unreachable!(
            "`connect` refuses `tcp_user_timeout` before opening a socket on \
             every platform that cannot honour it, so `Some` cannot reach \
             this function except on Linux: {timeout:?}"
        );
    }

    Ok(())
}

/// What a failed TLS handshake says about TLS, read from the driver's typed
/// error before [`DbError::from`] flattens it to text (#829).
///
/// The flattened text cannot tell the two cases that need opposite fixes
/// apart: the driver renders both a server refusing TLS and a certificate
/// this host does not accept as "error performing TLS handshake: …", and the
/// advice for the first — turn TLS off on a network you trust — is the wrong
/// one for the second, whose server does speak TLS.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TlsFailure {
    /// The server answered the SSL request with something other than `S`.
    Refused,
    /// The server's certificate failed verification: a wrong host name, an
    /// untrusted issuer, an expired certificate.
    Certificate,
    /// Anything else, which says nothing a TLS remedy would fix.
    Other,
}

/// The driver's own words for a refused SSL request (`connect_tls.rs` in
/// `tokio-postgres` 0.7.18), carried as the source of a TLS-kind error.
/// Compared whole, on that source only — never on the flattened message, which
/// a certificate failure shares.
const TLS_REFUSED: &str = "server does not support TLS";

/// How deep the cause chain is followed. The real one is three links deep
/// (driver, `io::Error`, `rustls::Error`); the bound is only so a cyclic or
/// pathological chain cannot hold the error path.
const CAUSE_DEPTH: usize = 16;

fn tls_failure(e: &(dyn std::error::Error + 'static)) -> TlsFailure {
    let mut next = e.source();
    for depth in 0..CAUSE_DEPTH {
        let Some(cause) = next else {
            break;
        };
        let io = cause.downcast_ref::<std::io::Error>();
        if depth == 0 && io.is_none() && cause.to_string() == TLS_REFUSED {
            return TlsFailure::Refused;
        }
        if let Some(rustls::Error::InvalidCertificate(_)) = cause.downcast_ref::<rustls::Error>() {
            return TlsFailure::Certificate;
        }
        // `io::Error::source` skips the error it wraps — it answers that
        // error's own source — so the rustls error a TLS stream reports
        // inside an `io::Error` is reached through `get_ref`.
        next = match io.and_then(std::io::Error::get_ref) {
            Some(inner) => Some(inner as &(dyn std::error::Error + 'static)),
            None => cause.source(),
        };
    }
    TlsFailure::Other
}

/// A TLS connection's failure, explained when the string named no `sslmode`
/// and the failure is one TLS advice fixes. The driver's error underneath is
/// kept as it always was; the explanation is this crate's own fixed text.
fn tls_connect_error(e: tokio_postgres::Error, defaulted: bool) -> DbError {
    let failure = if defaulted {
        tls_failure(&e)
    } else {
        TlsFailure::Other
    };
    let flat = DbError::from(e);
    match failure {
        TlsFailure::Refused => flat.context(
            "this connection string names no `sslmode`, so pbps required verified TLS; to \
             connect without TLS on a network you trust, add `sslmode=disable` to it",
        ),
        TlsFailure::Certificate => flat.context(
            "this connection string names no `sslmode`, so pbps required verified TLS, and the \
             server's certificate was not accepted; keep TLS on and check that the certificate \
             is valid, is issued by a CA this host trusts, and names the host this connection \
             string uses",
        ),
        TlsFailure::Other => flat,
    }
}

/// Whether the connection string chose its own `sslmode`.
///
/// Asked of the driver's own parser rather than of a second one written here:
/// the string is parsed again with `sslmode=disable` placed where the string's
/// own keys come after it, and a key the string names wins over the probe. The
/// two answers agree exactly when the string named one. A hand-written scan
/// would have to agree with the driver on quoting, escapes and the URL form,
/// and a disagreement in the unsafe direction is a silent `prefer`.
///
/// A probe the driver cannot parse is read as "not named", which lands on the
/// verified default — the direction a wrong answer here must fall in.
fn names_ssl_mode(connection_string: &str) -> bool {
    let is_url = connection_string.starts_with("postgres://")
        || connection_string.starts_with("postgresql://");
    let probe = if is_url {
        let (head, query) = url_query_split(connection_string);
        match query {
            Some(query) => format!("{head}?sslmode=disable&{query}"),
            None => format!("{head}?sslmode=disable"),
        }
    } else {
        format!("sslmode=disable {connection_string}")
    };
    match (connection_string.parse::<Config>(), probe.parse::<Config>()) {
        (Ok(given), Ok(probed)) => given.get_ssl_mode() == probed.get_ssl_mode(),
        _ => false,
    }
}

/// A URL split where the driver's own parser starts its query, and not at the
/// first `?` of the string (#830).
///
/// `tokio-postgres` reads the userinfo up to the **first** `@` before it looks
/// for a query, so `postgres://u:p?x@host/db` is the password `p?x` and no
/// query at all. Split at the string's first `?` instead, and the probe landed
/// inside the password, both parses kept `prefer`, and the string read as
/// having named its `sslmode` — the downgrade #311 closed, reopened for that
/// spelling. After the userinfo, the host stops at `/` or `?` and the path at
/// `?`, so the first `?` from there is the query's.
fn url_query_split(url: &str) -> (&str, Option<&str>) {
    let authority = url.find("://").map_or(0, |i| i + 3);
    let after_userinfo = url[authority..]
        .find('@')
        .map_or(authority, |i| authority + i + 1);
    match url[after_userinfo..].find('?') {
        Some(i) => {
            let at = after_userinfo + i;
            (&url[..at], Some(&url[at + 1..]))
        }
        None => (url, None),
    }
}

/// Whether this connection needs a TLS stack at all.
///
/// `sslmode=disable` is the one answer that needs none — and needing none is
/// not the same as having one that goes unused, because building one reads the
/// host's certificate store and fails where there is not one to read.
fn wants_tls(config: &Config) -> bool {
    config.get_ssl_mode() != tokio_postgres::config::SslMode::Disable
}

/// The protocols to advertise over ALPN, which is empty except for one case.
///
/// **Measured on PostgreSQL 18.6.** A direct SSL connection that offers no ALPN
/// is refused — `received direct SSL connection request without ALPN protocol
/// negotiation extension` in the server log — even though the TLS handshake
/// itself completes, so the failure arrives after it and reads as the
/// connection dropping. Neither `tokio-postgres` nor `tokio-postgres-rustls`
/// sets this, so without it `sslnegotiation=direct` could never connect at all.
///
/// Only for `Direct`: the `SSLRequest` negotiation the default uses asks for no
/// ALPN, and libpq offers none there either.
fn alpn(config: &Config) -> Vec<Vec<u8>> {
    if config.get_ssl_negotiation() == tokio_postgres::config::SslNegotiation::Direct {
        vec![b"postgresql".to_vec()]
    } else {
        Vec::new()
    }
}

/// Polls the connection future for as long as the client lives.
///
/// Held, not detached — see the module header. Generic because the future's
/// type carries the transport, and the transport is the one thing the two
/// branches of [`Conn::connect`] do not share.
fn hold<S, T>(connection: tokio_postgres::Connection<S, T>) -> DriverTask
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
    T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    DriverTask(tokio::spawn(async move {
        // The connection future resolves when the socket closes. Its error is
        // the socket's, and the next statement reports it with the context of
        // what was being run; logging it here would print a second failure
        // beside the real one.
        let _ = connection.await;
    }))
}

/// The TLS stack, chosen here rather than pinned by the driver.
///
/// ADR-0014's Limits name this: the spike used `NoTls`, and a real dialect
/// needs a stack — which is where open question 10's supply-chain story
/// rejoins. `rustls` with the platform's own trust store, and the same `rustls`
/// the other driver already resolves, so the tree carries one.
fn tls(config: &Config) -> Result<tokio_postgres_rustls::MakeRustlsConnect, DbError> {
    let mut roots = rustls::RootCertStore::empty();
    let native = rustls_native_certs::load_native_certs();
    // A trust store that failed to load is not an empty one. Connecting with no
    // roots would refuse every certificate and report it as the server's fault,
    // which is the shape this project keeps finding: absent, empty and
    // unreadable are three different things.
    if !native.errors.is_empty() && native.certs.is_empty() {
        return Err(DbError::BadConnectionString(format!(
            "cannot read this host's certificate trust store: {}",
            native
                .errors
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("; ")
        )));
    }
    roots.add_parsable_certificates(native.certs);
    // The provider is named, not looked up. `ClientConfig::builder()` asks
    // rustls for the *process* default, which exists only when exactly one
    // provider is compiled in — and it panics rather than erring when that is
    // not so. A panic inside a connection is not a failure this seam can
    // report, and which providers end up in the tree is decided by a
    // dependency's default features rather than by anything here. `tiberius`
    // names its own for the same reason, and this is the same answer on the
    // other side of the seam (DECISIONS 228).
    let mut client = rustls::ClientConfig::builder_with_provider(std::sync::Arc::new(
        rustls::crypto::aws_lc_rs::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .map_err(|e| DbError::BadConnectionString(format!("this build has no usable TLS: {e}")))?
    .with_root_certificates(roots)
    .with_no_client_auth();
    client.alpn_protocols = alpn(config);
    Ok(tokio_postgres_rustls::MakeRustlsConnect::new(client))
}

/// Owns each bound value for as long as the statement runs.
///
/// Boxed rather than borrowed from the `Param`s: this driver wants
/// `&dyn ToSql + Sync`, and `Param::OptStr` holds an `Option<&str>` whose
/// `ToSql` implementation is for the `Option` itself, so there is nothing in
/// the enum of the right shape to point at.
fn bind<'a>(
    params: &'a [Param<'a>],
) -> Vec<Box<dyn tokio_postgres::types::ToSql + Send + Sync + 'a>> {
    params
        .iter()
        .map(
            |p| -> Box<dyn tokio_postgres::types::ToSql + Send + Sync + 'a> {
                match *p {
                    Param::I32(v) => Box::new(v),
                    Param::I64(v) => Box::new(v),
                    Param::Str(v) => Box::new(v),
                    Param::OptStr(v) => Box::new(v),
                }
            },
        )
        .collect()
}

/// The three types the seam reads. See [`crate::mssql::Row`]'s note for why the
/// set is closed rather than blanket-implemented.
impl Row {
    pub(crate) fn str_by_name<'a>(&'a self, col: &str) -> Result<Option<&'a str>, DbError> {
        Ok(self.0.try_get::<_, Option<&str>>(col)?)
    }

    pub(crate) fn str_at(&self, idx: usize) -> Result<Option<&str>, DbError> {
        Ok(self.0.try_get::<_, Option<&str>>(idx)?)
    }

    pub(crate) fn i32_by_name(&self, col: &str) -> Result<Option<i32>, DbError> {
        Ok(self.0.try_get::<_, Option<i32>>(col)?)
    }

    pub(crate) fn i32_at(&self, idx: usize) -> Result<Option<i32>, DbError> {
        Ok(self.0.try_get::<_, Option<i32>>(idx)?)
    }

    pub(crate) fn i64_by_name(&self, col: &str) -> Result<Option<i64>, DbError> {
        Ok(self.0.try_get::<_, Option<i64>>(col)?)
    }

    pub(crate) fn i64_at(&self, idx: usize) -> Result<Option<i64>, DbError> {
        Ok(self.0.try_get::<_, Option<i64>>(idx)?)
    }

    pub(crate) fn i16_by_name(&self, col: &str) -> Result<Option<i16>, DbError> {
        Ok(self.0.try_get::<_, Option<i16>>(col)?)
    }

    pub(crate) fn i16_at(&self, idx: usize) -> Result<Option<i16>, DbError> {
        Ok(self.0.try_get::<_, Option<i16>>(idx)?)
    }

    pub(crate) fn bool_by_name(&self, col: &str) -> Result<Option<bool>, DbError> {
        Ok(self.0.try_get::<_, Option<bool>>(col)?)
    }

    pub(crate) fn bool_at(&self, idx: usize) -> Result<Option<bool>, DbError> {
        Ok(self.0.try_get::<_, Option<bool>>(idx)?)
    }

    /// PostgreSQL has no unsigned types, so nothing here is read as a `u8`.
    ///
    /// The trait is shared, so the method has to exist; what it must not do is
    /// invent a conversion. SQL Server reads `precision` and `scale` out of its
    /// catalog as `tinyint`, and a PostgreSQL query asking for one is a bug in
    /// that query — which is exactly what [`DbError::BadRow`] is for.
    pub(crate) fn u8_by_name(&self, col: &str) -> Result<Option<u8>, DbError> {
        Err(Self::no_u8(col))
    }

    pub(crate) fn u8_at(&self, idx: usize) -> Result<Option<u8>, DbError> {
        Err(Self::no_u8(&idx.to_string()))
    }

    fn no_u8(column: &str) -> DbError {
        DbError::BadRow(format!(
            "column `{column}` was read as an unsigned byte, which PostgreSQL has \
             no type for; the query asking for it is wrong"
        ))
    }
}

#[cfg(test)]
mod reuse_tests {
    use super::{REUSED_STATEMENTS, Recent};

    fn full() -> Recent<usize> {
        let mut recent = Recent(Vec::new());
        for n in 0..REUSED_STATEMENTS {
            recent.insert(&format!("q{n}"), n);
        }
        recent
    }

    #[test]
    fn one_text_past_the_cap_drops_the_least_recently_used() {
        let mut recent = full();
        recent.insert("one more", REUSED_STATEMENTS);
        assert_eq!(recent.0.len(), REUSED_STATEMENTS);
        assert_eq!(recent.get("q0"), None);
        assert_eq!(recent.get("q1"), Some(1));
        assert_eq!(recent.get("one more"), Some(REUSED_STATEMENTS));
    }

    #[test]
    fn a_text_used_again_outlives_the_ones_used_less_recently() {
        let mut recent = full();
        assert_eq!(recent.get("q0"), Some(0));
        recent.insert("one more", REUSED_STATEMENTS);
        assert_eq!(recent.get("q1"), None, "q1 became the oldest");
        assert_eq!(recent.get("q0"), Some(0));
    }

    #[test]
    fn only_the_exact_text_is_found_and_clearing_leaves_nothing() {
        let mut recent = full();
        assert_eq!(recent.get("q0 "), None);
        assert_eq!(recent.get("Q0"), None);
        recent.clear();
        assert_eq!(recent.get("q0"), None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_release_older_than_the_minimum_is_refused_by_name() {
        for num in [160_000, 160_013, 180_006] {
            assert!(supported(num).is_ok(), "{num}");
        }
        for (num, name) in [(150_010, "15.10"), (100_021, "10.21"), (90_624, "9.6.24")] {
            let error = supported(num).unwrap_err();
            assert!(
                matches!(&error, DbError::UnsupportedServer { found, .. } if found == name),
                "{num}: {error:?}"
            );
            assert_eq!(
                error.to_string(),
                format!("PostgreSQL {name} is not supported; pbps needs PostgreSQL 16 or later")
            );
        }
    }

    #[test]
    fn an_unreadable_server_version_is_an_error_not_a_pass() {
        assert_eq!(version_num(Some(Some("180006"))).unwrap(), 180_006);
        for answer in [None, Some(None), Some(Some("")), Some(Some("18.6"))] {
            assert!(
                matches!(version_num(answer), Err(DbError::BadRow(_))),
                "{answer:?}"
            );
        }
    }

    #[test]
    fn a_server_version_number_is_named_as_its_release() {
        assert_eq!(version_name(180_006), "18.6");
        assert_eq!(version_name(160_000), "16.0");
        assert_eq!(version_name(100_021), "10.21");
        // Before 10 the number had three parts.
        assert_eq!(version_name(90_624), "9.6.24");
        assert_eq!(version_name(90_500), "9.5.0");
    }

    fn endpoint_of(connection: &str) -> Result<(String, u16), DbError> {
        endpoint(&config_of(connection))
    }

    /// #311: whether a string chose its `sslmode` is the driver parser's
    /// answer, in both forms. Unnamed means verified TLS; named is honoured,
    /// insecure modes included — they are a choice once they are written.
    /// #829: a TLS failure is classified from the driver's typed cause chain,
    /// never from text. A certificate error inside the `io::Error` a TLS
    /// stream reports is found through `get_ref`; the driver's refusal is its
    /// own source and nothing deeper or io-wrapped; and lookalike text — a
    /// refusal sentence inside an `io::Error`, a message naming certificates,
    /// another rustls error — is neither.
    #[test]
    fn certificate_causes_survive_io_wrappers_without_text_matching() {
        #[derive(Debug)]
        struct Wrap(Box<dyn std::error::Error + Send + Sync>);
        impl std::fmt::Display for Wrap {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("error performing TLS handshake")
            }
        }
        impl std::error::Error for Wrap {
            fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
                Some(&*self.0)
            }
        }
        let io = |e: rustls::Error| std::io::Error::new(std::io::ErrorKind::InvalidData, e);
        let certificate =
            rustls::Error::InvalidCertificate(rustls::CertificateError::NotValidForName);

        assert_eq!(
            tls_failure(&Wrap(Box::new(io(certificate.clone())))),
            TlsFailure::Certificate
        );
        assert_eq!(
            tls_failure(&Wrap(Box::new(Wrap(Box::new(io(certificate)))))),
            TlsFailure::Certificate,
            "however deep the wrapping"
        );
        assert_eq!(tls_failure(&Wrap(TLS_REFUSED.into())), TlsFailure::Refused);

        for (case, other) in [
            (
                "the refusal sentence inside an io::Error",
                Wrap(Box::new(std::io::Error::other(TLS_REFUSED))),
            ),
            (
                "the refusal one cause deeper",
                Wrap(Box::new(Wrap(TLS_REFUSED.into()))),
            ),
            (
                "text that names a certificate",
                Wrap("invalid peer certificate: InvalidCertificate(NotValidForName)".into()),
            ),
            (
                "another rustls error",
                Wrap(Box::new(io(rustls::Error::AlertReceived(
                    rustls::AlertDescription::HandshakeFailure,
                )))),
            ),
            (
                "an io::Error with no inner error",
                Wrap(Box::new(std::io::Error::from(
                    std::io::ErrorKind::ConnectionReset,
                ))),
            ),
        ] {
            assert_eq!(tls_failure(&other), TlsFailure::Other, "{case}");
        }
    }

    #[test]
    fn only_a_string_that_names_its_sslmode_escapes_the_verified_default() {
        for named in [
            "host=db.example user=u sslmode=disable",
            "host=db.example user=u sslmode=prefer",
            "sslmode=require host=db.example user=u",
            "host=db.example user=u sslmode = disable",
            "postgres://u@db.example/app?sslmode=disable",
            "postgresql://u@db.example/app?connect_timeout=5&sslmode=prefer",
            // #830's negative half: the query after such a password still counts.
            "postgres://u:p?x@db.example/app?sslmode=disable",
            "postgres://u:p?x@db.example?sslmode=prefer",
        ] {
            assert!(names_ssl_mode(named), "{named}");
        }
        for unnamed in [
            "host=db.example user=u",
            // A value that merely spells the key is not the key.
            "host=db.example user=u password='x sslmode=disable'",
            "host=db.example user=u application_name=sslmode",
            "postgres://u@db.example/app",
            "postgres://u@db.example/app?connect_timeout=5",
            "postgres://u:sslmode%3Ddisable@db.example/app",
            // #830: a `?` in the userinfo is the password's, not a query.
            "postgres://u:p?x@db.example/app",
            "postgres://u:p?sslmode=disable@db.example/app",
            "postgresql://u:p?x@db.example",
        ] {
            assert!(!names_ssl_mode(unnamed), "{unnamed}");
        }
    }

    /// #311, the downgrade itself: a server that answers "N" to the SSL
    /// request and would ask for a cleartext password is never sent one when
    /// the string names no `sslmode`. Under the old `prefer` default the
    /// startup packet and the password followed the refusal. Asked in both
    /// forms, and in the URL form with a `?` in the password, which read as
    /// having named its `sslmode` until #830.
    #[tokio::test]
    async fn an_unnamed_sslmode_cannot_be_downgraded_to_a_cleartext_login() {
        for (password, connection) in [
            (
                "marker-311",
                "host=localhost port={port} user=synthetic password=marker-311 dbname=d",
            ),
            (
                "marker?830",
                "postgres://synthetic:marker?830@localhost:{port}/d",
            ),
        ] {
            refused_before_any_login(password, connection).await;
        }
    }

    async fn refused_before_any_login(password: &str, connection: &str) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a listener");
        let port = listener.local_addr().expect("the bound address").port();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.expect("a client");
            let mut request = [0; 8];
            socket
                .read_exact(&mut request)
                .await
                .expect("an SSL request");
            assert_eq!(request, [0, 0, 0, 8, 4, 210, 22, 47], "not an SSL request");
            socket.write_all(b"N").await.expect("the refusal");
            // Whatever the client sends next. If it is a startup packet, ask
            // for a cleartext password, as the attacker in #311 does.
            let mut after = Vec::new();
            let mut buf = [0; 1024];
            if let Ok(Ok(n)) =
                tokio::time::timeout(std::time::Duration::from_secs(2), socket.read(&mut buf)).await
                && n > 0
            {
                after.extend_from_slice(&buf[..n]);
                let _ = socket.write_all(&[b'R', 0, 0, 0, 8, 0, 0, 0, 3]).await;
                if let Ok(Ok(n)) =
                    tokio::time::timeout(std::time::Duration::from_secs(2), socket.read(&mut buf))
                        .await
                {
                    after.extend_from_slice(&buf[..n]);
                }
            }
            after
        });
        let error =
            match Conn::connect_as(&connection.replace("{port}", &port.to_string()), false).await {
                Ok(_) => panic!("{connection}: a server that refuses TLS must not be connected to"),
                Err(error) => error,
            };
        let after = server.await.expect("the fake server");
        assert!(
            !after
                .windows(password.len())
                .any(|w| w == password.as_bytes()),
            "{connection}: the password was sent after the TLS refusal: {after:?}"
        );
        assert!(
            after.is_empty(),
            "{connection}: the client carried on after the refusal"
        );
        assert!(
            error.to_string().contains("sslmode=disable"),
            "{connection}: {error}"
        );
    }

    /// The negative half: a string that names `sslmode=disable` is honoured —
    /// no SSL request at all — so a local server without TLS stays reachable
    /// once the operator has said so.
    #[tokio::test]
    async fn a_named_sslmode_disable_sends_no_ssl_request() {
        use tokio::io::AsyncReadExt;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a listener");
        let port = listener.local_addr().expect("the bound address").port();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.expect("a client");
            let mut head = [0; 8];
            socket.read_exact(&mut head).await.expect("a first packet");
            head
        });
        let client = tokio::spawn(async move {
            let _ = Conn::connect_as(
                &format!("host=localhost port={port} user=synthetic dbname=d sslmode=disable"),
                false,
            )
            .await;
        });
        let head = server.await.expect("the fake server");
        client.abort();
        // A startup packet (protocol 3.0 after the length), not an SSL request.
        assert_eq!(&head[4..8], &[0, 3, 0, 0], "{head:?}");
    }

    fn config_of(connection: &str) -> Config {
        connection.parse::<Config>().expect("a config parses")
    }

    /// A connection that has turned TLS off must not depend on a TLS stack.
    /// Building one reads the host's certificate store, so on a minimal image
    /// with none this was `sslmode=disable` refused over certificates it was
    /// never going to look at.
    #[test]
    fn only_a_connection_that_may_use_tls_asks_for_a_tls_stack() {
        assert!(!wants_tls(&config_of("host=db.example sslmode=disable")));
        assert!(wants_tls(&config_of("host=db.example sslmode=prefer")));
        assert!(wants_tls(&config_of("host=db.example sslmode=require")));
        // The default is `prefer`, so saying nothing still wants one.
        assert!(wants_tls(&config_of("host=db.example")));
    }

    /// ALPN is offered for direct SSL and for nothing else. Measured on
    /// PostgreSQL 18.6: a direct SSL connection offering none is refused —
    /// `received direct SSL connection request without ALPN protocol
    /// negotiation extension` — although the TLS handshake itself completes,
    /// so the failure arrives after it and reads as the connection dropping.
    #[test]
    fn alpn_is_offered_for_a_direct_ssl_connection_and_for_no_other() {
        assert_eq!(
            alpn(&config_of(
                "host=db.example sslmode=require sslnegotiation=direct"
            )),
            vec![b"postgresql".to_vec()]
        );
        assert!(
            alpn(&config_of("host=db.example sslmode=require")).is_empty(),
            "the SSLRequest negotiation asks for no ALPN, and libpq offers none"
        );
        assert!(alpn(&config_of("host=db.example sslmode=disable")).is_empty());
    }

    /// The ordinary case, and the two things the seam takes from the config
    /// rather than from the string: the host and port an error will name.
    #[test]
    fn a_single_tcp_host_is_the_endpoint_and_the_port_defaults() {
        assert_eq!(
            endpoint_of("host=db.example port=6543 user=u").expect("an endpoint"),
            ("db.example".to_owned(), 6543)
        );
        assert_eq!(
            endpoint_of("host=db.example user=u").expect("an endpoint"),
            ("db.example".to_owned(), 5432)
        );
    }

    /// Everything this seam cannot dial is **refused**, not redirected. Each of
    /// these used to fall through to `localhost:5432`, which on the machines
    /// that write them is a real server — so pbps would have connected to a
    /// different endpoint, under a different authentication method, and called
    /// it success.
    #[test]
    fn an_endpoint_this_seam_cannot_dial_is_refused_and_never_guessed() {
        for connection in [
            #[cfg(unix)]
            "host=/var/run/postgresql user=u",
            "hostaddr=10.0.0.5 host=db.example user=u",
            "host=first.example,second.example user=u",
            // One host and two ports: the driver's own path calls this
            // malformed, so taking the first would turn a string it refuses
            // into a connection to whichever port came first.
            "host=db.example port=5432,6432 user=u",
        ] {
            let error = endpoint_of(connection).expect_err(connection);
            assert!(
                matches!(error, DbError::BadConnectionString(_)),
                "{connection}: {error:?}"
            );
            // Never the fallback that made this a bug: the message has to say
            // what is wrong with the string, not name a host nobody asked for.
            assert!(
                !error.to_string().contains("localhost"),
                "{connection}: {error}"
            );
        }
    }

    /// `connect_timeout` below the ceiling is honoured exactly; saying
    /// nothing still gets `CONNECT_TIMEOUT`. Neither of these two is the shape
    /// this issue is about — the refusal below it.
    #[test]
    fn a_connect_timeout_within_the_ceiling_is_honoured_and_absent_is_the_ceiling() {
        assert_eq!(
            connect_budget(&config_of("host=db.example connect_timeout=5 user=u"))
                .expect("within the ceiling"),
            std::time::Duration::from_secs(5)
        );
        assert_eq!(
            connect_budget(&config_of("host=db.example connect_timeout=30 user=u"))
                .expect("exactly the ceiling"),
            crate::CONNECT_TIMEOUT
        );
        assert_eq!(
            connect_budget(&config_of("host=db.example user=u")).expect("nothing asked"),
            crate::CONNECT_TIMEOUT
        );
    }

    /// A `connect_timeout` past the ceiling is refused by name, naming the
    /// ceiling — not silently capped. Silent capping is the shape a parameter
    /// neither applied nor refused belongs to (issue #113, PITFALLS), applied
    /// to the one parameter pbps already had an opinion about before the
    /// string was read.
    #[test]
    fn a_connect_timeout_past_the_ceiling_is_refused_and_names_it() {
        let error = connect_budget(&config_of("host=db.example connect_timeout=60 user=u"))
            .expect_err("60s exceeds the 30s ceiling");
        assert!(
            matches!(error, DbError::BadConnectionString(_)),
            "{error:?}"
        );
        assert!(error.to_string().contains("30"), "{error}");
        assert!(error.to_string().contains("connect_timeout"), "{error}");
    }

    /// `connect_timeout=0` and a negative value are `tokio_postgres::Config`'s
    /// own way of saying "unset" — its string parser never calls the setter
    /// for either — so both fall back to `CONNECT_TIMEOUT` exactly like saying
    /// nothing, rather than this seam inventing a zero-second budget or a
    /// floor of its own.
    #[test]
    fn connect_timeout_zero_or_negative_is_the_parsers_own_unset_and_falls_back() {
        assert_eq!(
            connect_budget(&config_of("host=db.example connect_timeout=0 user=u"))
                .expect("zero is unset"),
            crate::CONNECT_TIMEOUT
        );
        assert_eq!(
            connect_budget(&config_of("host=db.example connect_timeout=-5 user=u"))
                .expect("negative is unset"),
            crate::CONNECT_TIMEOUT
        );
    }

    /// `Random` is the only value that reorders; the default and an explicit
    /// `Disable` both leave resolution order alone.
    #[test]
    fn only_load_balance_hosts_random_asks_for_reordering() {
        assert!(wants_random_order(&config_of(
            "host=db.example load_balance_hosts=random user=u"
        )));
        assert!(!wants_random_order(&config_of(
            "host=db.example load_balance_hosts=disable user=u"
        )));
        assert!(!wants_random_order(&config_of("host=db.example user=u")));
    }

    /// `keepalives=0` turns keepalive off and there is nothing to set; the
    /// default (saying nothing) keeps it on, which is the gap this issue is
    /// about — the driver's default and pbps's used to disagree.
    #[test]
    fn keepalives_off_asks_for_nothing_and_the_default_asks_for_something() {
        assert!(
            keepalive_settings(&config_of("host=db.example keepalives=0 user=u")).is_none(),
            "keepalives=0 must set nothing rather than the OS default"
        );
        assert!(
            keepalive_settings(&config_of("host=db.example user=u")).is_some(),
            "the driver's own default is keepalives on"
        );
    }

    /// The refusal branch, proved directly rather than trusted from a
    /// `#[cfg]` this machine's CI may never compile the other side of:
    /// honoured on Linux, refused by name (mentioning why) everywhere else,
    /// and nothing asked for is never refused anywhere.
    #[test]
    fn tcp_user_timeout_is_honoured_on_linux_and_refused_by_name_elsewhere() {
        let requested = Some(std::time::Duration::from_secs(5));

        assert_eq!(
            tcp_user_timeout_disposition(true, requested).expect("linux honours it"),
            requested
        );
        assert_eq!(
            tcp_user_timeout_disposition(true, None).expect("linux, nothing asked"),
            None
        );
        assert_eq!(
            tcp_user_timeout_disposition(false, None).expect("nothing asked, nothing refused"),
            None
        );

        let error = tcp_user_timeout_disposition(false, requested)
            .expect_err("a non-Linux target cannot honour TCP_USER_TIMEOUT");
        assert!(
            matches!(error, DbError::BadConnectionString(_)),
            "{error:?}"
        );
        assert!(error.to_string().contains("Linux"), "{error}");
        assert!(error.to_string().contains("tcp_user_timeout"), "{error}");
    }

    /// The ordering fix itself: a platform that cannot honour
    /// `tcp_user_timeout` refuses it before `open_socket` runs, not after —
    /// a review finding on PR #346 caught an earlier draft doing the second
    /// one, which meant an unsupported option on an unreachable endpoint was
    /// reported as a network failure instead of the promised named
    /// configuration refusal.
    ///
    /// `is_linux: false` regardless of the platform actually running this
    /// test — the point is the *ordering*, which `connect_as` lets a test
    /// pin without needing to run on the other platform for real.
    ///
    /// The endpoint is a loopback listener that would accept, and what is
    /// asserted is that it was never dialled. An earlier form named an
    /// unresolvable host and bounded the refusal by 200 ms, which told "no
    /// socket" from "a slow machine" only while the machine was idle (#2981).
    /// A listener's backlog does not depend on the clock: a refusal that ran
    /// after `open_socket` leaves a connection in it, and one that ran before
    /// leaves none. The error's type cannot tell the two apart here, since
    /// both orders end in the same refusal once the dial succeeds.
    #[tokio::test]
    async fn a_tcp_user_timeout_the_platform_cannot_honour_is_refused_before_any_socket_opens() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a loopback listener");
        let addr = listener.local_addr().expect("the listener's address");
        listener
            .set_nonblocking(true)
            .expect("a listener that answers at once when nothing waits");

        // A `match` rather than `expect_err`, because `Conn` has no `Debug` —
        // a connection is not a value to print (the same reason
        // `crates/pbps-pg/tests/live.rs`'s `refusal` helper does the same).
        let error = match Conn::connect_as(
            &format!(
                "host={} port={} user=u tcp_user_timeout=5",
                addr.ip(),
                addr.port()
            ),
            false,
        )
        .await
        {
            Ok(_) => panic!("this connection string must be refused, not connected"),
            Err(error) => error,
        };

        assert!(
            matches!(error, DbError::BadConnectionString(_)),
            "{error:?}"
        );
        assert!(error.to_string().contains("tcp_user_timeout"), "{error}");
        match listener.accept() {
            Err(nothing) if nothing.kind() == std::io::ErrorKind::WouldBlock => {}
            Ok((_, peer)) => panic!(
                "the refusal must run before any socket opens, but {peer} had already connected"
            ),
            Err(other) => panic!("the listener could not say whether it was dialled: {other}"),
        }

        // The control: the same listener does report a dial, so the empty
        // backlog above is an observation and not a listener that sees nothing.
        let dialled = std::net::TcpStream::connect(addr).expect("the listener accepts a dial");
        listener
            .set_nonblocking(false)
            .expect("a listener that waits for the dial just made");
        let (_, peer) = listener.accept().expect("the dial reaches the backlog");
        assert_eq!(
            peer,
            dialled.local_addr().expect("the dialling socket's address")
        );
    }

    /// The negative case beside the one above: with no `tcp_user_timeout` in
    /// the string, the same unreachable endpoint still reaches `open_socket`
    /// and fails as an ordinary network error — proving the ordering fix
    /// refuses only what it is supposed to, rather than swallowing a genuine
    /// `Connect`/`ConnectTimeout` into a configuration refusal it was never
    /// meant to produce.
    ///
    /// The endpoint stays bound without listening, so the OS refuses the dial
    /// immediately and no other process can take its port before this dials.
    #[tokio::test]
    async fn the_same_unreachable_endpoint_without_tcp_user_timeout_still_fails_as_a_network_error()
    {
        let socket = crate::test_support::refused_endpoint();
        let addr = socket.local_addr().expect("the reserved address");

        let error = match Conn::connect_as(
            &format!("host={} port={} user=u", addr.ip(), addr.port()),
            false,
        )
        .await
        {
            Ok(_) => panic!("the reserved endpoint never listens"),
            Err(error) => error,
        };

        assert!(
            matches!(
                error,
                DbError::Connect { .. } | DbError::ConnectTimeout { .. }
            ),
            "an ordinary network failure must still be one, not a configuration \
             refusal the ordering fix was never meant to produce: {error:?}"
        );
    }

    /// A connected loopback pair, so [`apply_socket_options`] has a real
    /// socket to act on without needing a live PostgreSQL server — these
    /// assertions are about what the OS did, not about the protocol.
    ///
    /// `#[cfg(target_os = "linux")]` for the same reason as its one caller,
    /// `keepalive_settings_land_on_the_real_socket_not_only_the_parsed_config`
    /// below: gated out on every other platform, so an ungated helper would
    /// compile with no caller there and fail `-D warnings`' `dead_code` lint
    /// (issue #113 review).
    #[cfg(target_os = "linux")]
    async fn connected_pair() -> (TcpStream, tokio::net::TcpListener) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a listener");
        let addr = listener.local_addr().expect("the bound address");
        let client = TcpStream::connect(addr).await.expect("connect");
        (client, listener)
    }

    /// The socket's own keepalive state after `apply_socket_options` — read
    /// back through `SockRef`, not through the `Config` that was just parsed.
    /// A test that only checked the parsed config would prove that parsing
    /// works and nothing about whether anything reached the OS, which is
    /// exactly the gap issue #113 is about.
    ///
    /// Positive: `keepalives=1` with an explicit idle turns `SO_KEEPALIVE` on
    /// and sets the idle time asked for. Negative: `keepalives=0` must leave
    /// the socket at the OS default (off on Linux) rather than at the
    /// driver's own default (on) — the exact conflation this issue exists to
    /// remove.
    ///
    /// `#[cfg(target_os = "linux")]` because `tcp_keepalive_time`'s getter is
    /// not available on every platform (`socket2`'s own gate excludes
    /// Windows), not because the setting itself is Linux-only.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn keepalive_settings_land_on_the_real_socket_not_only_the_parsed_config() {
        let (client, _listener) = connected_pair().await;
        let on = config_of("host=db.example keepalives=1 keepalives_idle=45 user=u");
        apply_socket_options(&client, &on, None, "test").expect("keepalive settings apply");
        let sock = SockRef::from(&client);
        assert!(
            sock.keepalive().expect("read keepalive back"),
            "keepalives=1 must turn SO_KEEPALIVE on"
        );
        assert_eq!(
            sock.tcp_keepalive_time().expect("read the idle time back"),
            std::time::Duration::from_secs(45),
            "keepalives_idle must reach the real socket, not only the parsed config"
        );

        let (client_off, _listener_off) = connected_pair().await;
        let off = config_of("host=db.example keepalives=0 user=u");
        apply_socket_options(&client_off, &off, None, "test")
            .expect("keepalives=0 applies cleanly");
        let sock_off = SockRef::from(&client_off);
        assert!(
            !sock_off.keepalive().expect("read keepalive back"),
            "keepalives=0 must leave the OS default off, not the driver's own \
             default of on"
        );
    }
}

/// Borrow the wire cell, avoiding an allocation proportional to its size.
struct WireCell<'a>(&'a [u8]);

impl<'a> tokio_postgres::types::FromSql<'a> for WireCell<'a> {
    fn from_sql(
        _: &tokio_postgres::types::Type,
        raw: &'a [u8],
    ) -> Result<Self, Box<dyn std::error::Error + Sync + Send>> {
        Ok(Self(raw))
    }
    fn accepts(_: &tokio_postgres::types::Type) -> bool {
        true
    }
}

fn render_cell(
    row: &tokio_postgres::Row,
    index: usize,
    remaining: &mut usize,
) -> crate::query::EvidenceCell {
    use crate::query::EvidenceCell;
    use tokio_postgres::types::{Kind, Type};
    let raw = match row.try_get::<_, Option<WireCell<'_>>>(index) {
        Ok(None) => return EvidenceCell::Null,
        Ok(Some(raw)) => raw.0,
        Err(_) => return EvidenceCell::Unrenderable,
    };
    let ty = row.columns()[index].type_();
    // Binary strings/enums are UTF-8; other arbitrary types are explicitly
    // unrenderable. Never invoke an output function or rewrite the user's SQL.
    let text = match *ty {
        Type::TEXT | Type::VARCHAR | Type::BPCHAR | Type::NAME | Type::UNKNOWN => {
            std::str::from_utf8(raw).ok()
        }
        _ if matches!(ty.kind(), Kind::Enum(_)) => std::str::from_utf8(raw).ok(),
        _ => None,
    };
    let scalar;
    let text = if let Some(text) = text {
        text
    } else {
        macro_rules! decode {
            ($t:ty) => {
                row.try_get::<_, $t>(index).ok().map(|v| v.to_string())
            };
        }
        scalar = match *ty {
            Type::BOOL => decode!(bool),
            Type::INT2 => decode!(i16),
            Type::INT4 => decode!(i32),
            Type::INT8 => decode!(i64),
            Type::OID => decode!(u32),
            Type::FLOAT4 => decode!(f32),
            Type::FLOAT8 => decode!(f64),
            _ => None,
        };
        let Some(text) = scalar.as_deref() else {
            return EvidenceCell::Unrenderable;
        };
        text
    };
    crate::query::text_cell(text, remaining)
}

#[cfg(test)]
mod assertion_task_tests {
    use super::DriverTask;

    #[tokio::test]
    async fn cancellation_during_connection_setup_does_not_detach_the_socket_task() {
        let task = tokio::spawn(std::future::pending::<()>());
        let abort = task.abort_handle();
        // No Conn exists yet during the initial server-version/zone reads.
        drop(DriverTask(task));
        let stopped = tokio::time::timeout(std::time::Duration::from_secs(1), async {
            while !abort.is_finished() {
                tokio::task::yield_now().await;
            }
        })
        .await;
        abort.abort();
        assert!(stopped.is_ok(), "the dropped owner detached its task");
    }
}
