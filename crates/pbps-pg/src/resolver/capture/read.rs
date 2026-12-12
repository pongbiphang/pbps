//! One owned, read-only snapshot and a fresh rendering-stability observation.
//! This reads inputs; coverage and runtime qualification belong to the caller
//! in this engine module, not to an arbitrary "verified" flag.

use super::logical::{Catalog, Row};
use super::{properties, queries, render::Selection};
use pbps_db::resolver::capture::ObjectIdentity;
use pbps_db::transport::QueryConnection;
use std::collections::{BTreeMap, BTreeSet};

mod cursor;

// Neither source-bearing rows nor physical witnesses implement Debug or
// Serialize. The witness is discarded when this capture has closed.
pub(super) struct Read {
    pub catalog: Catalog,
    pub major: u32,
    pub baseline: super::baseline::Baseline,
    pub session: super::session::Facts,
    /// What each requested dropped signature names in this snapshot.
    pub dropped: BTreeMap<super::DroppedSignature, Option<ObjectIdentity>>,
}

pub(super) use pbps_db::resolver::capture::CaptureError as Failure;

/// How long the owned capture keeps re-reading a catalog that keeps moving
/// (#2715, DEC-2715.1). Measured, another session's role DDL arrives in two
/// bursts of at most 0.3 s with 2.5 s or more between them, and one attempt
/// takes 1 to 2.5 s, so the bound is time and not a count: a count of three
/// over 400 ms still failed one run in ten.
const ATTEMPTS: u32 = 5;
const PAUSE: std::time::Duration = std::time::Duration::from_millis(200);
const BUDGET: std::time::Duration = std::time::Duration::from_secs(10);

/// The retry policy of [`owned`], apart from the reads so it can be pinned
/// without a server: only a witness that differs from the render asks for
/// another attempt, and only while both bounds hold.
struct Attempts {
    made: u32,
    started: std::time::Instant,
}

impl Attempts {
    fn new() -> Self {
        Self {
            made: 0,
            started: std::time::Instant::now(),
        }
    }

    /// One attempt ended `Changed`. How long to pause before the next, or the
    /// refusal that names the bound.
    fn changed(&mut self) -> Result<std::time::Duration, Failure> {
        self.made += 1;
        if self.made >= ATTEMPTS || self.started.elapsed() + PAUSE >= BUDGET {
            return Err(Failure::Unsettled {
                attempts: self.made,
                seconds: BUDGET.as_secs(),
            });
        }
        Ok(PAUSE)
    }
}

/// [`owned_with`] for a `qualify` with no facts of its own.
#[cfg(test)]
pub(super) async fn owned(
    conn: &mut impl QueryConnection,
    dropped: &BTreeSet<super::DroppedSignature>,
    mut qualify: impl FnMut(&Catalog, u32) -> Result<Selection, Failure>,
) -> Result<Read, Failure> {
    owned_with(conn, dropped, |catalog, major| {
        qualify(catalog, major).map(|selection| (selection, ()))
    })
    .await
    .map(|(read, ())| read)
}

/// One owned capture, re-run while the catalog changes under it: a change
/// that persists is read consistently by the next attempt and sealed, and one
/// that never settles inside the bound is refused as [`Failure::Unsettled`].
/// Only [`Failure::Changed`] is retried. A session-setting change, an
/// incomplete or unreadable catalog and the `held` subset check are not
/// concurrent changes of this server, and the apply's bracket
/// ([`in_callers_transaction`]) is never retried: a change there is the one
/// DEC-616.1 and SPEC 7.6 exist to refuse. `qualify` runs once per attempt.
///
/// A `qualify` that has facts of its own returns them with its selection, and
/// **nothing else leaves it**: an attempt whose
/// snapshot is rejected drops its facts with it, so the accepted read is
/// always paired with the facts of that same snapshot and a closure has no
/// outer state to leave stale between attempts (#2715 round 1).
pub(super) async fn owned_with<T>(
    conn: &mut impl QueryConnection,
    dropped: &BTreeSet<super::DroppedSignature>,
    mut qualify: impl FnMut(&Catalog, u32) -> Result<(Selection, T), Failure>,
) -> Result<(Read, T), Failure> {
    let mut attempts = Attempts::new();
    loop {
        match owned_once_with(conn, dropped, &mut qualify).await {
            Err(Failure::Changed) => tokio::time::sleep(attempts.changed()?).await,
            other => return other,
        }
    }
}

/// One attempt of [`owned_with`], for a test that pins what a single snapshot does.
#[cfg(test)]
pub(super) async fn owned_once(
    conn: &mut impl QueryConnection,
    dropped: &BTreeSet<super::DroppedSignature>,
    qualify: impl FnOnce(&Catalog, u32) -> Result<Selection, Failure>,
) -> Result<Read, Failure> {
    owned_once_with(conn, dropped, |catalog, major| {
        qualify(catalog, major).map(|selection| (selection, ()))
    })
    .await
    .map(|(read, ())| read)
}

/// The lifecycle owner must expire/drop the connection if this future is
/// cancelled. Ordinary failures roll back the transaction here; an already
/// open caller transaction is refused before BEGIN and is left untouched.
/// `qualify` is the adapter's private pre-render coverage check: in particular,
/// custom datum output must not run before its type has qualified.
async fn owned_once_with<T>(
    conn: &mut impl QueryConnection,
    dropped: &BTreeSet<super::DroppedSignature>,
    qualify: impl FnOnce(&Catalog, u32) -> Result<(Selection, T), Failure>,
) -> Result<(Read, T), Failure> {
    let mut facts = None;
    let qualify = |catalog: &Catalog, major: u32| {
        let (selection, kept) = qualify(catalog, major)?;
        facts = Some(kept);
        Ok(selection)
    };
    if in_transaction(conn).await? {
        return Err(Failure::CallerTransaction);
    }
    conn.query("BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY")
        .await
        .map_err(|_| Failure::Read)?;
    let outcome = within(conn, Framing::Owned, dropped, qualify).await;
    let (read, witnesses, environment) = match outcome {
        Ok(value) => {
            if conn.query("COMMIT").await.is_err() {
                let _ = conn.query("ROLLBACK").await;
                return Err(Failure::Close);
            }
            value
        }
        Err(error) => {
            conn.query("ROLLBACK").await.map_err(|_| Failure::Close)?;
            return Err(error);
        }
    };
    // The witness cursor gets its own fresh snapshot after rendering has
    // closed. Its pages must never reuse the earlier snapshot or observe a
    // different snapshot per fetch.
    let current = fresh_witnesses(conn, read.major).await?;
    if !environment.unchanged(&super::session::observe(conn).await?) {
        return Err(Failure::EnvironmentChanged);
    }
    if current != witnesses {
        return Err(Failure::Changed);
    }
    Ok((read, facts.ok_or(Failure::Incomplete)?))
}

/// The capture inside the caller's open `READ COMMITTED` transaction, which
/// apply's checks run in: before its first statement, and after its last,
/// where the read must see the transaction's own DDL and every concurrent
/// commit (DECISIONS 423, #616).
///
/// No statement here shares a snapshot with another, and a signature lookup
/// reads no snapshot at all: measured on 16 and 18, `to_regprocedure` sees a
/// routine committed after the transaction's snapshot was taken, and on 16
/// it can keep a search path its session computed before a membership
/// change. So the reads are bracketed instead. The first catalog read is one
/// cursor statement; every later one, the rendering pass and the lookups
/// included, runs before a last one-statement witness read, which must find
/// every row at the tuple version the first read did. A change that
/// survives the interval refuses here. One undone inside it leaves the
/// witnesses equal, and is answered by the caller: each lookup is compared
/// with the sealed one, and the candidates, namespaces, memberships and
/// settings it depends on with theirs, so a lookup a transient change moved
/// differs from the seal and is refused, never matched (DEC-616.1).
///
/// Under a savepoint made read-only, rolled back on every path: the
/// canonical settings the read sets are `is_local`, and the apply's
/// statements after it run under the session's own (DECISIONS 418).
pub(super) async fn in_callers_transaction(
    conn: &mut impl QueryConnection,
    dropped: &BTreeSet<super::DroppedSignature>,
    qualify: impl FnOnce(&Catalog, u32) -> Result<Selection, Failure>,
) -> Result<Read, Failure> {
    bracketed(conn, dropped, qualify, || Ok(())).await
}

/// [`in_callers_transaction`], running `between` after the lookups and
/// before the last read: where a test commits from another session.
async fn bracketed(
    conn: &mut impl QueryConnection,
    dropped: &BTreeSet<super::DroppedSignature>,
    qualify: impl FnOnce(&Catalog, u32) -> Result<Selection, Failure>,
    between: impl FnOnce() -> Result<(), Failure>,
) -> Result<Read, Failure> {
    if !in_transaction(conn).await? {
        return Err(Failure::NoTransaction);
    }
    conn.query("SAVEPOINT pbps_capture")
        .await
        .map_err(|_| Failure::Read)?;
    let outcome = async {
        conn.query("SET LOCAL transaction_read_only = on")
            .await
            .map_err(|_| Failure::Read)?;
        let (read, witnesses, environment) =
            within(conn, Framing::CallersTransaction, dropped, qualify).await?;
        between()?;
        // One statement, after every lookup and rendering read.
        let current = witness_read(conn, read.major).await?;
        if !environment.unchanged(&super::session::observe(conn).await?) {
            return Err(Failure::EnvironmentChanged);
        }
        if current != witnesses {
            return Err(Failure::Changed);
        }
        Ok(read)
    }
    .await;
    let unwound = match conn.query("ROLLBACK TO SAVEPOINT pbps_capture").await {
        Ok(_) => conn.query("RELEASE SAVEPOINT pbps_capture").await,
        Err(error) => Err(error),
    };
    match (outcome, unwound) {
        (Ok(read), Ok(_)) => Ok(read),
        (Ok(_), Err(_)) => Err(Failure::Close),
        (Err(error), _) => Err(error),
    }
}

/// Whether the connection is inside a transaction it has not ended.
async fn in_transaction(conn: &mut impl QueryConnection) -> Result<bool, Failure> {
    let token = crate::catalog::probe_token();
    conn.query(&crate::catalog::probe_set(&token))
        .await
        .map_err(|_| Failure::Read)?;
    let rows = conn
        .query(crate::catalog::PROBE_READ)
        .await
        .map_err(|_| Failure::Read)?;
    let [row] = rows.as_slice() else {
        return Err(Failure::Incomplete);
    };
    let probe = row
        .try_get::<&str>("probe")
        .map_err(|_| Failure::Incomplete)?
        .ok_or(Failure::Incomplete)?;
    Ok(probe == token)
}

/// Where a capture's statements run.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Framing {
    /// Its own `REPEATABLE READ READ ONLY` transaction.
    Owned,
    /// The caller's `READ COMMITTED` transaction, under a read-only savepoint.
    CallersTransaction,
}

type Witnesses = BTreeMap<String, BTreeSet<String>>;

/// Each dropped signature, looked up with the engine's own signature lookup
/// under the write path its `DROP` runs under, inside this snapshot; the
/// canonical path is restored afterwards. `None` where it names no routine of
/// the declared kind. A lookup the engine refuses, such as a spelling it
/// cannot parse, fails the capture: unreadable is never absent, and the
/// plan's `DROP` would fail on it too (#1124, #1148).
async fn identify(
    conn: &mut impl QueryConnection,
    dropped: &BTreeSet<super::DroppedSignature>,
) -> Result<BTreeMap<super::DroppedSignature, Option<ObjectIdentity>>, Failure> {
    let mut identified = BTreeMap::new();
    for signature in dropped {
        conn.query(&format!(
            "SELECT pg_catalog.set_config('search_path', {}, true)",
            crate::emit::value_literal(&signature.path)
        ))
        .await
        .map_err(|_| Failure::Read)?;
        let rows = conn
            .query(&format!(
                "SELECT n.nspname AS schema, p.proname AS name, p.prokind::pg_catalog.text AS kind, COALESCE((SELECT pg_catalog.json_agg(pg_catalog.json_build_array(tn.nspname, t.typname) ORDER BY a.ord) \
                 FROM pg_catalog.unnest(p.proargtypes::pg_catalog.oid[]) WITH ORDINALITY AS a(typ, ord) \
                 JOIN pg_catalog.pg_type t ON t.oid = a.typ JOIN pg_catalog.pg_namespace tn ON tn.oid = t.typnamespace), '[]')::text AS args \
                 FROM pg_catalog.pg_proc p JOIN pg_catalog.pg_namespace n ON n.oid = p.pronamespace \
                 WHERE p.oid = pg_catalog.to_regprocedure({})",
                crate::emit::value_literal(&signature.spelled)
            ))
            .await
            .map_err(|_| Failure::Read)?;
        let identity = match rows.as_slice() {
            [] => None,
            [row] => {
                let text = |field: &str| {
                    row.try_get::<&str>(field)
                        .ok()
                        .flatten()
                        .map(str::to_owned)
                        .ok_or(Failure::Incomplete)
                };
                if text("kind")? == signature.kind {
                    let args = serde_json::from_str::<Vec<[String; 2]>>(&text("args")?)
                        .map_err(|_| Failure::Incomplete)?;
                    Some(ObjectIdentity {
                        class: "pg_proc".into(),
                        name: vec![text("schema")?, text("name")?],
                        signature: args
                            .into_iter()
                            .map(|type_name| ObjectIdentity {
                                class: "pg_type".into(),
                                name: type_name.into(),
                                signature: Vec::new(),
                            })
                            .collect(),
                    })
                } else {
                    None
                }
            }
            _ => return Err(Failure::Incomplete),
        };
        identified.insert(signature.clone(), identity);
    }
    if !dropped.is_empty() {
        conn.query(&crate::catalog::capture_path())
            .await
            .map_err(|_| Failure::Read)?;
    }
    Ok(identified)
}

async fn within(
    conn: &mut impl QueryConnection,
    framing: Framing,
    dropped: &BTreeSet<super::DroppedSignature>,
    qualify: impl FnOnce(&Catalog, u32) -> Result<Selection, Failure>,
) -> Result<(Read, Witnesses, super::session::Observation), Failure> {
    conn.query(&crate::catalog::capture_path())
        .await
        .map_err(|_| Failure::Read)?;
    let environment = super::session::pin(conn).await?;
    let settings = conn.query("SELECT pg_catalog.current_setting('server_version_num') AS version, pg_catalog.current_setting('transaction_isolation') AS isolation, pg_catalog.current_setting('transaction_read_only') AS read_only").await.map_err(|_| Failure::Read)?;
    let [row] = settings.as_slice() else {
        return Err(Failure::Incomplete);
    };
    let isolation = match framing {
        Framing::Owned => "repeatable read",
        // Each statement sees every commit before it, which the witness
        // bracket depends on.
        Framing::CallersTransaction => "read committed",
    };
    if row
        .try_get::<&str>("isolation")
        .map_err(|_| Failure::Incomplete)?
        != Some(isolation)
        || row
            .try_get::<&str>("read_only")
            .map_err(|_| Failure::Incomplete)?
            != Some("on")
    {
        return Err(Failure::Incomplete);
    }
    let major = row
        .try_get::<&str>("version")
        .map_err(|_| Failure::Incomplete)?
        .and_then(|s| s.parse::<u32>().ok())
        .map(|n| n / 10000)
        .ok_or(Failure::Version)?;
    if !matches!(major, 16 | 18) {
        return Err(Failure::Version);
    }
    let (rows, witnesses) = batch(conn, major, None).await?;
    let raw = Catalog::new(rows).map_err(|_| Failure::Incomplete)?;
    properties::qualify_layout(&raw, major).map_err(|_| Failure::Incomplete)?;
    let session = environment.logical(&raw)?;
    let selected = qualify(&raw, major)?;
    // Ledger recipe facts deparse defaults/constraints too. They share the
    // qualified rendering boundary and cannot run before source/type coverage.
    let baseline = super::baseline::read(conn, &raw).await?;
    // Only the selected rows are read again, to render them; every other row
    // is the first pass's, in the same snapshot (#1538).
    let providers = providers(conn).await?;
    let (selection, held) = batch(conn, major, Some((&selected, providers))).await?;
    for (class, values) in &held {
        if !values.is_subset(&witnesses[class]) {
            return Err(Failure::Changed);
        }
    }
    let mut rows = raw.rows;
    selected
        .overlay(&mut rows, selection)
        .map_err(|_| Failure::Incomplete)?;
    let rendered = Catalog::new(rows).map_err(|_| Failure::Incomplete)?;
    let dropped = identify(conn, dropped).await?;
    Ok((
        Read {
            catalog: rendered,
            major,
            baseline,
            session,
            dropped,
        },
        witnesses,
        environment,
    ))
}

async fn providers(conn: &mut impl QueryConnection) -> Result<queries::Providers, Failure> {
    let rows = conn
        .query(queries::PROVIDERS)
        .await
        .map_err(|_| Failure::Read)?;
    let [row] = rows.as_slice() else {
        return Err(Failure::Incomplete);
    };
    let may_ask = |name| match text(row, name)? {
        Some("true") => Ok(true),
        Some("false") => Ok(false),
        Some(_) | None => Err(Failure::Incomplete),
    };
    Ok(queries::Providers {
        collation: may_ask("collations")?,
        database: may_ask("database_default")?,
    })
}

async fn batch(
    conn: &mut impl QueryConnection,
    major: u32,
    rendering: Option<(&Selection, queries::Providers)>,
) -> Result<(BTreeMap<String, Vec<Row>>, Witnesses), Failure> {
    let sql = queries::batch(major, rendering).map_err(|_| Failure::Incomplete)?;
    let mut catalogs: BTreeMap<String, Vec<Row>> = properties::CLASSES
        .iter()
        .map(|class| ((*class).into(), Vec::new()))
        .collect();
    let mut witnesses = empty_witnesses();
    let mut markers = BTreeSet::new();
    cursor::read(conn, &sql, |row| {
        let class = text(&row, "part")?.ok_or(Failure::Incomplete)?;
        let members = catalogs.get_mut(class).ok_or(Failure::Incomplete)?;
        let body = text(&row, "body")?;
        let witness = text(&row, "witness")?;
        let Some(body) = body else {
            if witness.is_some() || !markers.insert(class.to_owned()) {
                return Err(Failure::Incomplete);
            }
            return Ok(());
        };
        members.push(serde_json::from_str(body).map_err(|_| Failure::Incomplete)?);
        add_witness(&mut witnesses, class, witness)?;
        Ok(())
    })
    .await?;
    if markers.len() != properties::CLASSES.len() {
        return Err(Failure::Incomplete);
    }
    Ok((catalogs, witnesses))
}

fn text<'a>(row: &'a pbps_db::Row, name: &str) -> Result<Option<&'a str>, Failure> {
    row.try_get::<&str>(name).map_err(|_| Failure::Incomplete)
}

fn empty_witnesses() -> Witnesses {
    properties::CLASSES
        .iter()
        .map(|class| ((*class).into(), BTreeSet::new()))
        .collect()
}

fn add_witness(witnesses: &mut Witnesses, class: &str, value: Option<&str>) -> Result<(), Failure> {
    let values = witnesses.get_mut(class).ok_or(Failure::Incomplete)?;
    if !values.insert(value.ok_or(Failure::Incomplete)?.to_owned()) {
        return Err(Failure::Incomplete);
    }
    Ok(())
}

async fn fresh_witnesses(
    conn: &mut impl QueryConnection,
    major: u32,
) -> Result<Witnesses, Failure> {
    conn.query("BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY")
        .await
        .map_err(|_| Failure::Read)?;
    let result = async {
        conn.query(&crate::catalog::capture_path())
            .await
            .map_err(|_| Failure::Read)?;
        witness_read(conn, major).await
    }
    .await;
    let end = if result.is_ok() { "COMMIT" } else { "ROLLBACK" };
    if conn.query(end).await.is_err() {
        let _ = conn.query("ROLLBACK").await;
        return Err(Failure::Close);
    }
    result
}

/// Every class's witnesses, in one cursor statement and so one snapshot.
async fn witness_read(conn: &mut impl QueryConnection, major: u32) -> Result<Witnesses, Failure> {
    let mut witnesses = empty_witnesses();
    let mut markers = BTreeSet::new();
    let sql = queries::witness(major).map_err(|_| Failure::Incomplete)?;
    cursor::read(conn, &sql, |row| {
        let class = text(&row, "part")?.ok_or(Failure::Incomplete)?;
        if !witnesses.contains_key(class) {
            return Err(Failure::Incomplete);
        }
        match text(&row, "witness")? {
            Some(value) => add_witness(&mut witnesses, class, Some(value))?,
            None if markers.insert(class.to_owned()) => (),
            None => return Err(Failure::Incomplete),
        }
        Ok(())
    })
    .await?;
    if markers.len() != witnesses.len() {
        return Err(Failure::Incomplete);
    }
    Ok(witnesses)
}

#[cfg(test)]
mod tests {
    use super::super::logical;
    use super::*;
    use pbps_db::{Conn, Driver};

    // The writer runs on its own connection/runtime so the adapter's private,
    // synchronous pre-render qualifier can place a real committed DDL change
    // precisely between the two reads without a timing-dependent sleep.
    fn writer(connection: String, sql: &'static str) -> Result<(), Failure> {
        std::thread::spawn(move || {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|_| Failure::Read)?
                .block_on(async {
                    let mut conn = Conn::connect(Driver::Postgres, &connection)
                        .await
                        .map_err(|_| Failure::Read)?;
                    conn.execute("SET lock_timeout='2s'; SET statement_timeout='10s'")
                        .await
                        .map_err(|_| Failure::Read)?;
                    conn.execute(sql).await.map_err(|_| Failure::Read)
                })
        })
        .join()
        .map_err(|_| Failure::Read)?
    }

    fn fixture_selection(catalog: &Catalog, _: u32) -> Result<Selection, Failure> {
        // This test creates only known builtin/synthetic output types. The
        // production coordinator must qualify its own requested closure.
        let mut selection = Selection::default();
        for &class in properties::CLASSES {
            for row in &catalog.rows[class] {
                selection
                    .include(class, row)
                    .map_err(|_| Failure::Incomplete)?;
            }
        }
        Ok(selection)
    }

    async fn restored(conn: &mut Conn) {
        let rows = conn.query("SELECT current_setting('search_path') AS path, current_setting('timezone') AS zone, current_setting('transaction_isolation') AS isolation").await.unwrap();
        assert_eq!(rows[0].try_get::<&str>("path").unwrap(), Some("app"));
        assert_eq!(
            rows[0].try_get::<&str>("zone").unwrap(),
            Some("Pacific/Honolulu")
        );
        assert_eq!(
            rows[0].try_get::<&str>("isolation").unwrap(),
            Some("read committed")
        );
        let token = crate::catalog::probe_token();
        conn.query(&crate::catalog::probe_set(&token))
            .await
            .unwrap();
        let rows = conn.query(crate::catalog::PROBE_READ).await.unwrap();
        assert_ne!(
            rows[0].try_get::<&str>("probe").unwrap(),
            Some(token.as_str())
        );
    }

    #[tokio::test]
    #[ignore = "needs both live PostgreSQL versions; PBPS_TEST_PG_DB and PBPS_TEST_PG_OLD_DB"]
    async fn owned_capture_rejects_mixed_rendering_and_restores_its_session() {
        for variable in ["PBPS_TEST_PG_OLD_DB", "PBPS_TEST_PG_DB"] {
            let base = std::env::var(variable).expect("live PostgreSQL fixture setting");
            assert!(
                !base.contains("://"),
                "capture fixtures require libpq keyword settings"
            );
            let name = format!(
                "pbps_capture612_{}",
                crate::catalog::probe_token().replace('-', "_")
            );
            let mut admin = Conn::connect(Driver::Postgres, &base).await.unwrap();
            admin
                .execute(&format!("CREATE DATABASE {name}"))
                .await
                .unwrap();
            let role = format!("{name}_reader");
            admin
                .execute(&format!(
                    "CREATE ROLE {role} NOLOGIN IN ROLE pg_read_all_settings"
                ))
                .await
                .unwrap();
            let fixture_role = role.clone();
            let connection = format!("{base} dbname={name}");
            // A panic in the isolated test task still reaches database cleanup.
            let result = tokio::spawn(exercise_owned_capture(connection, fixture_role)).await;
            admin
                .execute(&format!("DROP DATABASE {name} WITH (FORCE)"))
                .await
                .unwrap();
            admin.execute(&format!("DROP ROLE {role}")).await.unwrap();
            result.expect("owned capture fixture failed after cleanup");
        }
    }

    /// The capture inside a caller's transaction (#616): a change another
    /// session commits between its first catalog read and its last, kept or
    /// undone, refuses; with none it reads, and leaves the caller's
    /// transaction and session as they were. A caller transaction of another
    /// isolation is not read in.
    #[tokio::test]
    #[ignore = "needs both live PostgreSQL versions; PBPS_TEST_PG_DB and PBPS_TEST_PG_OLD_DB"]
    async fn the_capture_in_a_callers_transaction_refuses_a_commit_between_its_reads() {
        for variable in ["PBPS_TEST_PG_OLD_DB", "PBPS_TEST_PG_DB"] {
            let base = std::env::var(variable).expect("live PostgreSQL fixture setting");
            let name = format!(
                "pbps_caller616_{}",
                crate::catalog::probe_token().replace('-', "_")
            );
            let mut admin = Conn::connect(Driver::Postgres, &base).await.unwrap();
            admin
                .execute(&format!("CREATE DATABASE {name}"))
                .await
                .unwrap();
            let connection = format!("{base} dbname={name}");
            let result = tokio::spawn(exercise_callers_transaction(connection)).await;
            admin
                .execute(&format!("DROP DATABASE {name} WITH (FORCE)"))
                .await
                .unwrap();
            result.expect("caller-transaction capture fixture failed after cleanup");
        }
    }

    async fn exercise_callers_transaction(connection: String) {
        let mut conn = Conn::connect(Driver::Postgres, &connection).await.unwrap();
        conn.execute("CREATE SCHEMA app; CREATE TABLE app.a(id integer); SET search_path=app; SET timezone='Pacific/Honolulu'").await.unwrap();
        let begin = "BEGIN ISOLATION LEVEL READ COMMITTED";
        // The transaction's own uncommitted table is read; nothing else
        // happened, so the capture reads.
        conn.execute(begin).await.unwrap();
        conn.execute("CREATE TABLE app.own(id integer)")
            .await
            .unwrap();
        let read = in_callers_transaction(&mut conn, &BTreeSet::new(), fixture_selection)
            .await
            .unwrap();
        assert!(
            read.catalog.rows["pg_class"]
                .iter()
                .any(|row| { logical::string(row, "relname") == Ok("own") })
        );
        // The caller's settings and its writable transaction are its own
        // again.
        let rows = conn.query("SELECT current_setting('search_path') AS path, current_setting('timezone') AS zone, current_setting('transaction_read_only') AS ro").await.unwrap();
        assert_eq!(rows[0].try_get::<&str>("path").unwrap(), Some("app"));
        assert_eq!(
            rows[0].try_get::<&str>("zone").unwrap(),
            Some("Pacific/Honolulu")
        );
        assert_eq!(rows[0].try_get::<&str>("ro").unwrap(), Some("off"));
        conn.execute("CREATE TABLE app.after(id integer)")
            .await
            .unwrap();
        // Committed by another session between the first read and the last.
        let changed = in_callers_transaction(&mut conn, &BTreeSet::new(), |catalog, major| {
            writer(connection.clone(), "ALTER TABLE app.a RENAME TO changed")?;
            fixture_selection(catalog, major)
        })
        .await;
        assert!(
            matches!(changed, Err(Failure::Changed)),
            "a commit between the reads was accepted"
        );
        // And undone before the last read: the tuple versions still differ.
        let aba = in_callers_transaction(&mut conn, &BTreeSet::new(), |catalog, major| {
            writer(connection.clone(), "ALTER TABLE app.changed RENAME TO a")?;
            writer(connection.clone(), "ALTER TABLE app.a RENAME TO changed")?;
            fixture_selection(catalog, major)
        })
        .await;
        assert!(
            matches!(aba, Err(Failure::Changed)),
            "change-and-restore escaped the witnesses"
        );
        // After the rendering and the lookups, before the last read: only
        // the last read's witnesses can see it.
        let late = bracketed(&mut conn, &BTreeSet::new(), fixture_selection, || {
            writer(connection.clone(), "ALTER TABLE app.changed RENAME TO a")
        })
        .await;
        assert!(
            matches!(late, Err(Failure::Changed)),
            "a commit after the lookups was accepted"
        );
        // Negative: the same bracket with nothing committed reads.
        bracketed(&mut conn, &BTreeSet::new(), fixture_selection, || Ok(()))
            .await
            .unwrap();
        // The caller's transaction survives a refused capture.
        let rows = conn.query("SELECT count(*)::text AS n FROM pg_catalog.pg_class WHERE relname IN ('own', 'after')").await.unwrap();
        assert_eq!(rows[0].try_get::<&str>("n").unwrap(), Some("2"));
        conn.execute("ROLLBACK").await.unwrap();
        // Under another isolation the bracket does not hold: refused.
        conn.execute("BEGIN ISOLATION LEVEL REPEATABLE READ")
            .await
            .unwrap();
        let repeatable =
            in_callers_transaction(&mut conn, &BTreeSet::new(), fixture_selection).await;
        assert!(
            matches!(repeatable, Err(Failure::Incomplete)),
            "a repeatable-read caller was read in"
        );
        conn.execute("ROLLBACK").await.unwrap();
        // And outside any transaction there is none to read in.
        let outside = in_callers_transaction(&mut conn, &BTreeSet::new(), fixture_selection).await;
        assert!(matches!(outside, Err(Failure::NoTransaction)));
    }

    async fn exercise_owned_capture(connection: String, fixture_role: String) {
        let mut conn = Conn::connect(Driver::Postgres, &connection).await.unwrap();
        conn.execute("CREATE SCHEMA app; CREATE TABLE app.a(id integer); CREATE VIEW app.v AS SELECT id FROM app.a; SET search_path=app; SET timezone='Pacific/Honolulu'; SET default_transaction_isolation='read committed'").await.unwrap();
        // A setting for a role in every database is a `pg_db_role_setting`
        // row with `setdatabase = 0`, which the class's read scope keeps. The
        // rendering pass must not keep it too: that class has nothing to
        // render (#1538 review).
        conn.execute(&format!("ALTER ROLE {fixture_role} SET work_mem = '8MB'"))
            .await
            .unwrap();
        let read = owned_once(&mut conn, &BTreeSet::new(), |catalog, major| {
            // A new catalog property must be noticed even though the
            // SQL projection still names only previously known fields.
            let relation = catalog.rows["pg_class"]
                .iter()
                .find(|row| {
                    logical::string(row, "relname") == Ok("pg_proc")
                        && catalog
                            .object(
                                "pg_namespace",
                                logical::number(row, "relnamespace").unwrap(),
                            )
                            .unwrap()
                            .name
                            == ["pg_catalog"]
                })
                .unwrap();
            let relation = logical::number(relation, "oid").unwrap();
            let mut rows = catalog.rows.clone();
            let mut extra = rows["pg_attribute"]
                .iter()
                .find(|row| {
                    logical::number(row, "attrelid") == Ok(relation)
                        && logical::string(row, "attname") == Ok("prosrc")
                })
                .unwrap()
                .clone();
            extra.insert("attnum".into(), serde_json::json!(30000));
            extra.insert(
                "attname".into(),
                serde_json::json!("future_resolution_input"),
            );
            rows.get_mut("pg_attribute").unwrap().push(extra);
            let newer = Catalog::new(rows).unwrap_or_else(|e| panic!("{e:?}"));
            assert!(
                properties::qualify_layout(&newer, major).is_err(),
                "unknown catalog fields must refuse complete property coverage"
            );
            fixture_selection(catalog, major)
        })
        .await
        .unwrap();
        assert!(matches!(read.major, 16 | 18));
        assert!(read.catalog.rows["pg_rewrite"].iter().any(|row| {
            row["__definitions"]["complete"]
                .as_str()
                .is_some_and(|s| s.contains("app.a"))
        }));
        restored(&mut conn).await;

        let changed = owned_once(&mut conn, &BTreeSet::new(), |catalog, major| {
            writer(connection.clone(), "ALTER TABLE app.a RENAME TO changed")?;
            fixture_selection(catalog, major)
        })
        .await;
        assert!(
            matches!(changed, Err(Failure::Changed)),
            "a mixed snapshot/rendered definition was accepted"
        );
        restored(&mut conn).await;
        conn.execute("ALTER TABLE app.changed RENAME TO a")
            .await
            .unwrap();
        let aba = owned_once(&mut conn, &BTreeSet::new(), |catalog,major| { writer(connection.clone(),"ALTER TABLE app.a RENAME TO temporary_name; ALTER TABLE app.temporary_name RENAME TO a")?; fixture_selection(catalog,major) }).await;
        assert!(
            matches!(aba, Err(Failure::Changed)),
            "change-and-restore escaped the rendering witness"
        );
        restored(&mut conn).await;

        let candidate = owned_once(&mut conn, &BTreeSet::new(), |catalog, major| {
            writer(
                connection.clone(),
                "CREATE FUNCTION app.arriving(integer) RETURNS integer LANGUAGE SQL RETURN $1+1",
            )?;
            fixture_selection(catalog, major)
        })
        .await;
        assert!(
            matches!(candidate, Err(Failure::Changed)),
            "a candidate arriving between catalog reads must invalidate capture"
        );
        restored(&mut conn).await;
        conn.execute("DROP FUNCTION app.arriving(integer)")
            .await
            .unwrap();

        let refusal =
            owned_once(&mut conn, &BTreeSet::new(), |_, _| Err(Failure::Incomplete)).await;
        assert!(matches!(refusal, Err(Failure::Incomplete)));
        restored(&mut conn).await;
        let scope = super::super::CaptureScope {
            retained: Default::default(),
            candidates: Default::default(),
        };
        let before_role = super::super::capture(&mut conn, &scope).await.unwrap();
        conn.execute(&format!("SET ROLE {fixture_role}"))
            .await
            .unwrap();
        let (inherited, changes) = super::super::recapture(&mut conn, &before_role)
            .await
            .unwrap();
        assert!(changes.iter().any(|change| change.change==pbps_db::resolver::capture::InputChange::Environment),"effective role must be a captured input");
        let (_, changes) = super::super::recapture(&mut conn, &inherited)
            .await
            .unwrap();
        assert!(
            changes.is_empty(),
            "unchanged inherited privileges must pass"
        );
        conn.execute("RESET ROLE").await.unwrap();
        conn.execute(&format!("ALTER ROLE {fixture_role} NOINHERIT"))
            .await
            .unwrap();
        let (_, changes) = super::super::recapture(&mut conn, &before_role)
            .await
            .unwrap();
        assert!(
            changes.iter().any(|change| {
                change.change == pbps_db::resolver::capture::InputChange::Properties
                    && change.object.as_ref().is_some_and(|id| {
                        id.class == "pg_authid" && id.name == [fixture_role.clone()]
                    })
            }),
            "role inheritance properties must be captured"
        );
        conn.execute(&format!("ALTER ROLE {fixture_role} INHERIT"))
            .await
            .unwrap();
        conn.execute(&format!(
            "REVOKE SELECT ON pg_catalog.pg_cast FROM PUBLIC; SET ROLE {fixture_role}"
        ))
        .await
        .unwrap();
        let unreadable = owned_once(&mut conn, &BTreeSet::new(), |_, _| {
            panic!("unreadable catalog must fail before qualification")
        })
        .await;
        assert!(
            matches!(unreadable, Err(Failure::Read)),
            "unreadable catalog was treated as absent"
        );
        restored(&mut conn).await;
        conn.execute("RESET ROLE; GRANT SELECT ON pg_catalog.pg_cast TO PUBLIC")
            .await
            .unwrap();
        conn.execute("BEGIN; CREATE TEMP TABLE caller_owned(value integer); INSERT INTO caller_owned VALUES (1)").await.unwrap();
        let caller = owned_once(&mut conn, &BTreeSet::new(), |_, _| {
            panic!("must refuse before reading")
        })
        .await;
        assert!(matches!(caller, Err(Failure::CallerTransaction)));
        let rows = conn
            .query("SELECT count(*)::text AS count FROM caller_owned")
            .await
            .unwrap();
        assert_eq!(rows[0].try_get::<&str>("count").unwrap(), Some("1"));
        conn.execute("ROLLBACK").await.unwrap();
        restored(&mut conn).await;

        // shell_out always raises without reading its datum; this
        // needs no native fixture library or invalid memory layout.
        // A raw catalog is readable even when its type cannot render.
        conn.execute("CREATE TYPE app.unqualified; CREATE FUNCTION app.type_in(cstring) RETURNS app.unqualified LANGUAGE internal IMMUTABLE AS 'textin'; CREATE FUNCTION app.type_out(app.unqualified) RETURNS cstring LANGUAGE internal AS 'shell_out'; CREATE TYPE app.unqualified (INPUT=app.type_in,OUTPUT=app.type_out,INTERNALLENGTH=variable,STORAGE=extended); CREATE TABLE app.unselected(value app.unqualified DEFAULT 'private-fixture'); CREATE TABLE app.fast_default(id integer); INSERT INTO app.fast_default VALUES (1); ALTER TABLE app.fast_default ADD value app.unqualified DEFAULT 'private-fixture'; CREATE FUNCTION app.unselected_function(value app.unqualified DEFAULT 'private-fixture') RETURNS integer LANGUAGE sql AS 'SELECT 1' ").await.unwrap();
        let unselected =
            owned_once(&mut conn, &BTreeSet::new(), |_, _| Ok(Selection::default())).await;
        assert!(
            unselected.is_ok(),
            "an unselected output handler was invoked"
        );
        restored(&mut conn).await;
        let selected = owned_once(&mut conn, &BTreeSet::new(), fixture_selection).await;
        assert!(
            matches!(selected, Err(Failure::Read)),
            "required unreadable output was accepted"
        );
        restored(&mut conn).await;
    }
}

#[cfg(test)]
mod large_tests;

#[cfg(test)]
mod subscripting_tests;

#[cfg(test)]
mod coverage_tests;

#[cfg(test)]
mod expression_tests;

#[cfg(test)]
mod range_tests;

#[cfg(test)]
mod merge_scalar_tests;

#[cfg(test)]
mod stored_tests;

#[cfg(test)]
mod role_tests;

#[cfg(test)]
mod settle_tests;
