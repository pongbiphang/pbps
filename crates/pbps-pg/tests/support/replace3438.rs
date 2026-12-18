//! #3438: what keeps the rebuild of an edited routine, and what a scratch
//! proves about replacing it. Both pinned engines.

use super::*;
use pbps_model::{Module, ModuleId, ModuleKind, ModuleRestate};
use pbps_pg::modules::replace::{self, Probed};

/// A database of its own on one server, holding `setup`.
struct Fixture {
    server: String,
    name: String,
    conn: Conn,
}

impl Fixture {
    async fn new(variable: &str, tag: &str, setup: &str) -> Self {
        let server = std::env::var(variable).expect(variable);
        let name = format!("pbps_test_{tag}_{}", std::process::id());
        let mut admin = Conn::connect(Driver::Postgres, &server).await.unwrap();
        admin
            .execute(&format!("DROP DATABASE IF EXISTS {name} WITH (FORCE)"))
            .await
            .unwrap();
        admin
            .execute(&format!("CREATE DATABASE {name}"))
            .await
            .unwrap();
        let settings: Vec<String> = server
            .split_whitespace()
            .filter(|part| !part.starts_with("dbname="))
            .map(str::to_owned)
            .chain([format!("dbname={name}")])
            .collect();
        let mut conn = Conn::connect(Driver::Postgres, &settings.join(" "))
            .await
            .unwrap();
        conn.execute(setup).await.unwrap();
        Self { server, name, conn }
    }

    async fn drop(self) {
        std::mem::drop(self.conn);
        let mut admin = Conn::connect(Driver::Postgres, &self.server).await.unwrap();
        let _ = admin
            .execute(&format!(
                "DROP DATABASE IF EXISTS {} WITH (FORCE)",
                self.name
            ))
            .await;
    }
}

fn routine(signature: &str) -> ModuleId {
    signature.parse().unwrap()
}

/// One routine per way of being depended on, so that each answer is about one.
const DEPENDENTS: &str = "
    CREATE SCHEMA app;
    CREATE FUNCTION app.on_check(x integer) RETURNS integer LANGUAGE sql IMMUTABLE AS 'SELECT x';
    CREATE TABLE app.c(x integer CHECK (app.on_check(x) > 0));
    CREATE FUNCTION app.on_domain(x integer) RETURNS integer LANGUAGE sql IMMUTABLE AS 'SELECT x';
    CREATE DOMAIN app.positive AS integer CHECK (app.on_domain(VALUE) > 0);
    CREATE FUNCTION app.on_index(x integer) RETURNS integer LANGUAGE sql IMMUTABLE AS 'SELECT x';
    CREATE TABLE app.i(x integer);
    CREATE INDEX i_x ON app.i (app.on_index(x));
    CREATE FUNCTION app.on_predicate(x integer) RETURNS boolean LANGUAGE sql IMMUTABLE AS 'SELECT x > 0';
    CREATE INDEX i_p ON app.i (x) WHERE app.on_predicate(x);
    CREATE FUNCTION app.on_exclusion(x integer) RETURNS integer LANGUAGE sql IMMUTABLE AS 'SELECT x';
    CREATE TABLE app.e(x integer, EXCLUDE USING btree (app.on_exclusion(x) WITH =));
    CREATE FUNCTION app.on_generated(x integer) RETURNS integer LANGUAGE sql IMMUTABLE AS 'SELECT x';
    CREATE TABLE app.g(x integer, y integer GENERATED ALWAYS AS (app.on_generated(x)) STORED);
    CREATE FUNCTION app.on_partition(x integer) RETURNS integer LANGUAGE sql IMMUTABLE AS 'SELECT x';
    CREATE TABLE app.p(x integer) PARTITION BY RANGE (app.on_partition(x));
    CREATE FUNCTION app.on_matview(x integer) RETURNS integer LANGUAGE sql IMMUTABLE AS 'SELECT x';
    CREATE MATERIALIZED VIEW app.m AS SELECT app.on_matview(1) AS one;
    CREATE FUNCTION app.on_operator(x integer, y integer) RETURNS boolean LANGUAGE sql IMMUTABLE AS 'SELECT x > y';
    CREATE OPERATOR app.>>> (LEFTARG = integer, RIGHTARG = integer, FUNCTION = app.on_operator);
    CREATE FUNCTION app.wrapped(x integer) RETURNS integer LANGUAGE sql IMMUTABLE AS 'SELECT x';
    CREATE FUNCTION app.wrapper(x integer) RETURNS integer LANGUAGE sql IMMUTABLE
        BEGIN ATOMIC SELECT app.wrapped(x); END;
    CREATE TABLE app.w(x integer CHECK (app.wrapper(x) > 0));
    CREATE FUNCTION app.folded(s integer, x integer) RETURNS integer LANGUAGE sql IMMUTABLE AS 'SELECT s + x';
    CREATE AGGREGATE app.total(integer) (SFUNC = app.folded, STYPE = integer, INITCOND = '0');
    CREATE FUNCTION app.over_total() RETURNS integer LANGUAGE sql IMMUTABLE
        BEGIN ATOMIC SELECT app.total(v) FROM (VALUES (1)) AS t(v); END;
    CREATE TABLE app.a(x integer CHECK (x > app.over_total()));
    CREATE FUNCTION app.viewed(x integer) RETURNS integer LANGUAGE sql IMMUTABLE AS 'SELECT x';
    CREATE VIEW app.through AS SELECT app.viewed(1) AS one;
    CREATE FUNCTION app.reads_through() RETURNS integer LANGUAGE sql IMMUTABLE
        BEGIN ATOMIC SELECT one FROM app.through; END;
    CREATE TABLE app.v(x integer CHECK (x > app.reads_through()));
    CREATE FUNCTION app.typed(x integer) RETURNS integer LANGUAGE sql IMMUTABLE AS 'SELECT x';
    CREATE VIEW app.shape AS SELECT app.typed(1) AS one;
    CREATE FUNCTION app.takes_row(r app.shape) RETURNS integer LANGUAGE sql IMMUTABLE AS 'SELECT 1';
    CREATE TABLE app.r(x integer CHECK (x > app.takes_row(NULL)));
    CREATE FUNCTION app.listed(x integer) RETURNS integer LANGUAGE sql IMMUTABLE AS 'SELECT x';
    CREATE VIEW app.item AS SELECT app.listed(1) AS one;
    CREATE FUNCTION app.takes_list(r app.item[]) RETURNS integer LANGUAGE sql IMMUTABLE AS 'SELECT 1';
    CREATE TABLE app.l(x integer CHECK (x > app.takes_list(NULL)));
    CREATE FUNCTION app.free(x integer) RETURNS integer LANGUAGE sql IMMUTABLE AS 'SELECT x';
    CREATE TABLE app.f(x integer DEFAULT app.free(1), y integer);
    CREATE DOMAIN app.defaulted AS integer DEFAULT app.free(2);
    CREATE VIEW app.free_view AS SELECT app.free(y) AS one FROM app.f;
    ALTER TABLE app.f ENABLE ROW LEVEL SECURITY;
    CREATE POLICY p ON app.f USING (app.free(y) > 0);
    CREATE FUNCTION app.stamp() RETURNS trigger LANGUAGE plpgsql AS 'BEGIN RETURN new; END';
    CREATE TRIGGER s BEFORE INSERT ON app.f FOR EACH ROW
        WHEN (app.free(new.y) > 0) EXECUTE FUNCTION app.stamp();
    CREATE TRIGGER s2 BEFORE UPDATE ON app.f FOR EACH ROW EXECUTE FUNCTION app.stamp();
    CREATE FUNCTION app.caller(x integer) RETURNS integer LANGUAGE sql BEGIN ATOMIC SELECT app.free(x); END;
    CREATE STATISTICS app.spread ON (app.free(y)) FROM app.f;
    CREATE FUNCTION app.tied(x integer) RETURNS integer LANGUAGE sql AS 'SELECT x';
    ALTER FUNCTION app.tied(integer) DEPENDS ON EXTENSION plpgsql;
";

async fn the_walk_classifies(variable: &str, tag: &str) {
    let mut db = Fixture::new(variable, tag, DEPENDENTS).await;
    db.conn.execute("BEGIN").await.unwrap();
    for (signature, holder) in [
        ("app.on_check(integer)", "c_x_check"),
        ("app.on_domain(integer)", "positive_check"),
        ("app.on_index(integer)", "i_x"),
        ("app.on_predicate(integer)", "i_p"),
        ("app.on_exclusion(integer)", "e_"),
        ("app.on_generated(integer)", "column y of table app.g"),
        ("app.on_partition(integer)", "app.p"),
        ("app.on_matview(integer)", "materialized view app.m"),
        ("app.on_operator(integer,integer)", "operator"),
        ("app.wrapped(integer)", "w_x_check"),
        ("app.folded(integer,integer)", "a_x_check"),
        ("app.viewed(integer)", "v_x_check"),
        ("app.typed(integer)", "r_x_check"),
        ("app.listed(integer)", "l_x_check"),
    ] {
        let facts = replace::target_facts(&mut db.conn, &routine(signature), ModuleKind::Function)
            .await
            .unwrap();
        let why = facts
            .rebuild
            .unwrap_or_else(|| panic!("{signature}: replaced"));
        assert!(why.contains(holder), "{signature}: {why}");
    }
    let free = replace::target_facts(
        &mut db.conn,
        &routine("app.free(integer)"),
        ModuleKind::Function,
    )
    .await
    .unwrap();
    assert_eq!(free.rebuild, None, "{free:?}");
    assert!(free.restate.is_empty(), "{free:?}");
    assert_eq!(free.statistics.len(), 1, "{free:?}");
    assert!(free.statistics[0].0.contains("app.spread"), "{free:?}");
    assert!(free.statistics[0].1.contains("app.f"), "{free:?}");
    let tied = replace::target_facts(
        &mut db.conn,
        &routine("app.tied(integer)"),
        ModuleKind::Function,
    )
    .await
    .unwrap();
    assert_eq!(tied.rebuild, None, "{tied:?}");
    assert_eq!(
        tied.restate
            .depends_on_extensions
            .iter()
            .map(pbps_model::ObjectLocalName::raw)
            .collect::<Vec<_>>(),
        ["plpgsql"]
    );
    assert!(tied.statistics.is_empty(), "{tied:?}");
    db.conn.execute("ROLLBACK").await.unwrap();
    db.drop().await;
}

/// Every routine of `app` with its OID and text.
async fn routines(conn: &mut Conn) -> Vec<String> {
    conn.query(
        "SELECT p.oid::text || ' ' || pg_catalog.pg_get_functiondef(p.oid) AS routine
           FROM pg_catalog.pg_proc p
           JOIN pg_catalog.pg_namespace n ON n.oid = p.pronamespace
          WHERE n.nspname = 'app' AND p.prokind IN ('f', 'p')
          ORDER BY 1",
    )
    .await
    .unwrap()
    .iter()
    .map(|row| row.try_get::<&str>("routine").unwrap().unwrap().to_owned())
    .collect()
}

const PROBED: &str = "
    CREATE SCHEMA app;
    CREATE TABLE app.t(x integer);
    CREATE FUNCTION app.f(x integer) RETURNS integer LANGUAGE sql AS 'SELECT x';
    CREATE FUNCTION app.caller(x integer) RETURNS integer LANGUAGE sql BEGIN ATOMIC SELECT app.f(x); END;
    CREATE VIEW app.over AS SELECT app.f(1) AS one;
    CREATE FUNCTION app.counted() RETURNS bigint LANGUAGE sql
        BEGIN ATOMIC SELECT pg_catalog.count(*) FROM app.t; END;
    ALTER TABLE app.t ADD COLUMN n bigint DEFAULT app.counted();
    CREATE FUNCTION app.many() RETURNS SETOF integer LANGUAGE sql ROWS 10 AS 'SELECT 1';
    CREATE FUNCTION app.few() RETURNS SETOF integer LANGUAGE sql AS 'SELECT 1';
    CREATE PROCEDURE app.run(x integer) LANGUAGE sql AS 'SELECT x';
    CREATE FUNCTION app.two(x integer) RETURNS integer LANGUAGE sql AS 'SELECT x';
    CREATE FUNCTION app.two(x bigint) RETURNS integer LANGUAGE sql AS 'SELECT 2';
    CREATE FUNCTION app.based(x integer) RETURNS integer LANGUAGE sql AS 'SELECT x';
    CREATE DOMAIN app.defaulted AS integer DEFAULT app.based(1);
    CREATE FUNCTION app.casts() RETURNS integer LANGUAGE sql
        BEGIN ATOMIC SELECT (1::app.defaulted)::integer; END;
    CREATE TABLE app.holding(v app.defaulted);
    CREATE FUNCTION app.reads_holding() RETURNS bigint LANGUAGE sql
        BEGIN ATOMIC SELECT pg_catalog.count(*) FROM app.holding; END;
";

async fn a_probe(variable: &str, tag: &str) {
    let mut db = Fixture::new(variable, tag, PROBED).await;
    let pg = Postgres::new();
    db.conn.execute("BEGIN").await.unwrap();
    db.conn
        .execute("SET LOCAL check_function_bodies = on")
        .await
        .unwrap();
    let start = routines(&mut db.conn).await;
    let ask = |kind, definition: &str| Module {
        kind,
        description: None,
        definition: definition.to_owned(),
        options: Default::default(),
    };
    let function = |definition: &str| ask(ModuleKind::Function, definition);
    for (signature, module, expected) in [
        (
            "app.f(integer)",
            function("(x integer) RETURNS bigint LANGUAGE sql AS 'SELECT x::bigint'"),
            "cannot change return type",
        ),
        (
            "app.f(integer)",
            function("(x bigint) RETURNS integer LANGUAGE sql AS 'SELECT 1'"),
            "second routine",
        ),
        (
            "app.two(integer)",
            function("(x bigint) RETURNS integer LANGUAGE sql AS 'SELECT 3'"),
            "another overload",
        ),
        (
            "app.f(integer)",
            function(
                "(x integer) RETURNS integer LANGUAGE sql BEGIN ATOMIC SELECT app.caller(x); END",
            ),
            "function app.caller(integer)",
        ),
        (
            "app.f(integer)",
            function(
                "(x integer) RETURNS integer LANGUAGE sql BEGIN ATOMIC SELECT one FROM app.over; END",
            ),
            "view app.over",
        ),
        (
            "app.f(integer)",
            function("(x integer) RETURNS integer LANGUAGE sql BEGIN ATOMIC SELECT app.f(x); END"),
            "function app.f(integer)",
        ),
        (
            "app.based(integer)",
            function(
                "(x integer) RETURNS integer LANGUAGE sql BEGIN ATOMIC SELECT app.casts(); END",
            ),
            "function app.casts()",
        ),
        (
            "app.based(integer)",
            function(
                "(x integer) RETURNS integer LANGUAGE sql \
                 BEGIN ATOMIC SELECT app.reads_holding()::integer; END",
            ),
            "function app.reads_holding()",
        ),
        (
            "app.few()",
            function("() RETURNS SETOF integer LANGUAGE sql ROWS 10 AS 'SELECT 2'"),
            "`ROWS`",
        ),
        (
            "app.run(integer)",
            ask(
                ModuleKind::Procedure,
                "(INOUT x integer) LANGUAGE sql AS 'SELECT x'",
            ),
            "",
        ),
    ] {
        let said = replace::probe(&mut db.conn, &pg, &routine(signature), &module)
            .await
            .unwrap();
        let Probed::Rebuild(why) = said else {
            panic!("{signature} {}: replaced", module.definition);
        };
        assert!(why.contains(expected), "{signature}: {why}");
        assert_eq!(routines(&mut db.conn).await, start, "{why}");
    }
    // A rejected candidate leaves no savepoint behind it. Releasing one that
    // was left would succeed, so the name must be unknown by now.
    db.conn.execute("SAVEPOINT after_rejections").await.unwrap();
    let left = db
        .conn
        .execute("RELEASE SAVEPOINT pbps_replace_probe")
        .await
        .expect_err("a rejected candidate left its savepoint open");
    assert_eq!(left.server_error_code().as_deref(), Some("3B001"), "{left}");
    db.conn
        .execute("ROLLBACK TO SAVEPOINT after_rejections")
        .await
        .unwrap();
    // A tail after the declaration is refused before any of it runs.
    for tail in [
        "CREATE TABLE app.leak(i integer)",
        "GRANT EXECUTE ON FUNCTION app.f(integer) TO pg_monitor",
    ] {
        let module = function(&format!(
            "(x integer) RETURNS integer LANGUAGE sql AS 'SELECT x'; {tail}"
        ));
        let said = replace::probe(&mut db.conn, &pg, &routine("app.f(integer)"), &module)
            .await
            .unwrap();
        let Probed::Rebuild(why) = said else {
            panic!("{tail}: replaced");
        };
        assert!(why.contains("multiple commands"), "{why}");
        assert_eq!(routines(&mut db.conn).await, start, "{why}");
        let leaked = db
            .conn
            .query("SELECT pg_catalog.to_regclass('app.leak')::text AS made")
            .await
            .unwrap();
        assert_eq!(leaked[0].try_get::<&str>("made").unwrap(), None);
    }
    // A dependency the old body already had is not one the replace adds, and
    // an accepted replace stays for the next candidate to be judged beside.
    for (signature, module) in [
        (
            "app.counted()",
            function(
                "() RETURNS bigint LANGUAGE sql BEGIN ATOMIC SELECT pg_catalog.count(*) + 1 FROM app.t; END",
            ),
        ),
        (
            "app.f(integer)",
            function("(x integer) RETURNS integer LANGUAGE sql AS 'SELECT x + 1'"),
        ),
        (
            "app.two(integer)",
            function("(x integer) RETURNS integer LANGUAGE sql AS 'SELECT x + 1'"),
        ),
        (
            "app.based(integer)",
            function("(x integer) RETURNS integer LANGUAGE sql AS 'SELECT x + 1'"),
        ),
    ] {
        assert_eq!(
            replace::probe(&mut db.conn, &pg, &routine(signature), &module)
                .await
                .unwrap(),
            Probed::Replaced,
            "{signature}"
        );
    }
    let after = routines(&mut db.conn).await;
    assert_ne!(after, start);
    let oids = |all: &[String]| {
        all.iter()
            .map(|r| r.split(' ').next().unwrap().to_owned())
            .collect::<std::collections::BTreeSet<_>>()
    };
    assert_eq!(oids(&after), oids(&start));
    db.conn.execute("ROLLBACK").await.unwrap();
    db.drop().await;
}

/// The statement an apply runs between its two asks, written by hand.
async fn asked_around(conn: &mut Conn, statement: &str) -> Result<(), String> {
    let id = routine("app.two(integer)");
    let restate = ModuleRestate::default();
    replace::recheck(conn, &id, ModuleKind::Function, &restate, false)
        .await
        .map_err(|e| e.to_string())?;
    conn.execute(statement).await.map_err(|e| e.to_string())?;
    replace::recheck(conn, &id, ModuleKind::Function, &restate, true)
        .await
        .map_err(|e| e.to_string())
}

async fn the_second_ask(variable: &str, tag: &str) {
    let mut db = Fixture::new(variable, tag, PROBED).await;
    db.conn.execute("BEGIN").await.unwrap();
    // A statement of the same transaction wrote the row first, so its `xmin`
    // is this transaction's already when the replace writes it again.
    db.conn
        .execute("GRANT EXECUTE ON FUNCTION app.two(integer) TO pg_monitor")
        .await
        .unwrap();
    asked_around(
        &mut db.conn,
        "CREATE OR REPLACE FUNCTION app.two(x integer) RETURNS integer LANGUAGE sql AS 'SELECT x'",
    )
    .await
    .unwrap();
    let refused = asked_around(
        &mut db.conn,
        "CREATE OR REPLACE FUNCTION app.two(x bigint) RETURNS integer LANGUAGE sql AS 'SELECT 3'",
    )
    .await
    .unwrap_err();
    assert!(refused.contains("another overload"), "{refused}");
    db.conn.execute("ROLLBACK").await.unwrap();
    db.drop().await;
}

#[tokio::test]
#[ignore = "needs a live PostgreSQL 16; set PBPS_TEST_PG_OLD_DB"]
async fn the_replace_walk_classifies_every_dependent_on_pg16() {
    the_walk_classifies("PBPS_TEST_PG_OLD_DB", "walk3438").await;
}

#[tokio::test]
#[ignore = "needs a live PostgreSQL 18; set PBPS_TEST_PG_DB"]
async fn the_replace_walk_classifies_every_dependent_on_pg18() {
    the_walk_classifies("PBPS_TEST_PG_DB", "walk3438").await;
}

#[tokio::test]
#[ignore = "needs a live PostgreSQL 16; set PBPS_TEST_PG_OLD_DB"]
async fn a_probe_leaves_the_scratch_catalog_as_it_was_on_pg16() {
    a_probe("PBPS_TEST_PG_OLD_DB", "probe3438").await;
}

#[tokio::test]
#[ignore = "needs a live PostgreSQL 18; set PBPS_TEST_PG_DB"]
async fn a_probe_leaves_the_scratch_catalog_as_it_was_on_pg18() {
    a_probe("PBPS_TEST_PG_DB", "probe3438").await;
}

#[tokio::test]
#[ignore = "requires a PostgreSQL 16 fixture"]
async fn the_second_ask_follows_a_row_the_transaction_already_wrote_on_pg16() {
    the_second_ask("PBPS_TEST_PG_OLD_DB", "replace3438b16").await;
}

#[tokio::test]
#[ignore = "requires a PostgreSQL 18 fixture"]
async fn the_second_ask_follows_a_row_the_transaction_already_wrote_on_pg18() {
    the_second_ask("PBPS_TEST_PG_DB", "replace3438b18").await;
}
