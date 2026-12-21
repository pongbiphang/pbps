//! A question asked after `data:` writes rows, judged by the engine over what
//! the writes leave (ADR-0021, DEC-3442.12, DEC-3442.13, #3442). Each answer is
//! held against the plan's own statements run on the same rows.

use super::replay3442::{
    add, broken, check, collisions, engine_takes, key_copy, left, nulls, nulls_in, of_check, on,
    retype, servers, set, temporary_objects, tighten, unasked, unique,
};
use super::*;
use pbps_db::ProbeAnswer;
use pbps_dialect::{ApplyFacts, Preflight};
use pbps_model::operation::Snapshot;
use pbps_model::plan_names::PlanNames;
use pbps_model::{
    Cell, Change, ChangeSet, Generated, Partitions, RowChange, TypeValueChange, Uid, UidKind,
    ValueSource,
};

/// A database of this test's own on `server`, so that the schema read back for
/// the pre-flight holds nothing another test is changing.
struct Db {
    server: String,
    name: String,
    conn: Conn,
}

impl Db {
    async fn create(server: &str, tag: &str) -> Db {
        let name = format!("pbps_test_{tag}_{}", std::process::id());
        let mut admin = on(server).await;
        admin
            .execute(&format!("DROP DATABASE IF EXISTS {name} WITH (FORCE)"))
            .await
            .expect("clear a database left by an earlier run");
        admin
            .execute(&format!("CREATE DATABASE {name}"))
            .await
            .expect("create the test database");
        let server = server.to_owned();
        let conn = on(&format!("{server} dbname={name}")).await;
        Db { server, name, conn }
    }

    /// A session that has loaded nothing.
    async fn session(&self) -> Conn {
        on(&format!("{} dbname={}", self.server, self.name)).await
    }

    async fn run(&mut self, sql: &str) {
        self.conn
            .execute(sql)
            .await
            .unwrap_or_else(|e| panic!("{sql}: {e:?}"));
    }

    async fn drop(self) {
        std::mem::drop(self.conn);
        let mut admin = on(&self.server).await;
        let _ = admin
            .execute(&format!("DROP DATABASE {} WITH (FORCE)", self.name))
            .await;
    }
}

/// The pre-flight as apply runs it: the schema read from the database, the
/// read sets asked of the engine, and the project's copy bound.
async fn asked_bounded(conn: &mut Conn, changes: &ChangeSet, bound_mb: Option<u32>) -> Preflight {
    let pulled = pbps_pg::catalog::introspect(conn)
        .await
        .expect("read the fixture's schema");
    let mut ids = plan_fixture::ids(changes);
    // A real plan's identities hold every stored column, one each.
    for (table, held) in &pulled.schema.tables {
        if !ids.tables.values().any(|t| t == table) {
            ids.tables.insert(
                Uid::derived(UidKind::Table, &table.shown().to_string(), 0),
                table.clone(),
            );
        }
        for column in held.columns.keys() {
            let column = table.column(column);
            if !ids.columns.values().any(|c| *c == column) {
                let spelled = format!("{}.{}", table.shown(), column.name.shown());
                ids.columns
                    .insert(Uid::derived(UidKind::Column, &spelled, 0), column);
            }
        }
    }
    let names = PlanNames::of(&changes.changes, &ids).unwrap();
    let partitions = Partitions::of(&pulled.schema);
    let snapshot = Snapshot {
        schema: &pulled.schema,
        ids: &ids,
    };
    let facts = ApplyFacts {
        reads: pbps_pg::ask_reads(
            conn,
            &Default::default(),
            &names,
            &partitions,
            Some(snapshot),
        )
        .await
        .expect("the shape's transaction opens and closes"),
        copy_bound_mb: bound_mb,
        ..Default::default()
    };
    Postgres::new().preflight_with_facts(&names, &partitions, Some(snapshot), &facts)
}

async fn asked(conn: &mut Conn, changes: &ChangeSet) -> Preflight {
    asked_bounded(conn, changes, None).await
}

fn typed(types: &[(&str, &str)]) -> std::collections::BTreeMap<pbps_model::ColumnName, ColumnType> {
    types.iter().map(|(c, t)| ((*c).into(), ty(t))).collect()
}

fn value(spelled: Option<&str>) -> Value {
    spelled.map_or(Value::Null, |v| Value::Text(v.to_owned()))
}

/// The row `id` = `key`, spelling `values`, leaving `defaults` to the table.
/// `types` are the table's other columns.
fn insert(
    table: &TableName,
    key: &str,
    values: &[(&str, Option<&str>)],
    defaults: &[(&str, &str)],
    types: &[(&str, &str)],
) -> Change {
    Change::Row(RowChange::InsertRow {
        table: table.clone(),
        key_column: "id".into(),
        identity_key: false,
        key: key.into(),
        row: Row(values
            .iter()
            .map(|(c, v)| ((*c).into(), value(*v)))
            .collect()),
        defaults: defaults
            .iter()
            .map(|(c, d)| ((*c).into(), (*d).to_owned()))
            .collect(),
        types: typed(types),
    })
}

fn update_cell(table: &TableName, key: &str, column: &str, of: &str, after: Cell) -> Change {
    Change::Row(RowChange::UpdateRow {
        table: table.clone(),
        key_column: "id".into(),
        key: key.into(),
        columns: [(column.into(), (Cell::Value(Value::Null), after))].into(),
        unchanged: Default::default(),
        types: Default::default(),
        after_types: typed(&[(column, of)]),
        key_type: Some(ty("integer")),
    })
}

fn update(table: &TableName, key: &str, column: &str, of: &str, to: &str) -> Change {
    update_cell(table, key, column, of, Cell::Value(value(Some(to))))
}

fn delete(table: &TableName, key: &str) -> Change {
    Change::Row(RowChange::DeleteRow {
        table: table.clone(),
        key_column: "id".into(),
        key: key.into(),
        row: Default::default(),
        key_type: Some(ty("integer")),
        cause: pbps_model::change::DeleteCause::Undeclared,
        dropped: Default::default(),
        types: Default::default(),
        after_types: Default::default(),
    })
}

fn items() -> TableName {
    TableName::new("app", "items")
}

#[tokio::test]
#[ignore = "needs live PostgreSQL 16 and 18; run scripts/live-tests-pg.sh"]
async fn a_check_after_declared_rows_is_counted_over_what_they_leave() {
    for server in servers() {
        let mut db = Db::create(&server, "writes3442_check").await;
        db.run(
            "CREATE SCHEMA app; CREATE TABLE app.items (id integer PRIMARY KEY, qty integer);
             INSERT INTO app.items VALUES (1, 5), (2, -1), (3, -2);",
        )
        .await;
        let t = items();
        // Row 2 is repaired, row 3 deleted, and row 4 arrives broken or not.
        for (arriving, rows) in [("-7", 1), ("7", 0)] {
            let changes = set(vec![
                update(&t, "2", "qty", "integer", "3"),
                insert(
                    &t,
                    "4",
                    &[("qty", Some(arriving))],
                    &[],
                    &[("qty", "integer")],
                ),
                delete(&t, "3"),
                check(&t, "ck_qty", "qty > 0"),
            ]);
            let report = asked(&mut db.conn, &changes).await;
            assert!(of_check(&report, "ck_qty").pour.is_some(), "{report:#?}");
            assert_eq!(broken(&mut db.conn, &report, "ck_qty").await, rows);
            let ran = engine_takes(
                &mut db.conn,
                &format!(
                    "UPDATE app.items SET qty = '3' WHERE id = 2;
                     INSERT INTO app.items (id, qty) VALUES (4, '{arriving}');
                     DELETE FROM app.items WHERE id = 3;
                     ALTER TABLE app.items ADD CONSTRAINT ck_qty CHECK (qty > 0);"
                ),
            )
            .await;
            assert_eq!(ran.err(), (rows > 0).then(|| "23514".to_owned()));
        }
        assert_eq!(temporary_objects(&mut db.conn).await, "0");
        db.drop().await;
    }
}

#[tokio::test]
#[ignore = "needs live PostgreSQL 16 and 18; run scripts/live-tests-pg.sh"]
async fn a_key_after_declared_rows_compares_the_values_the_engine_stores() {
    for server in servers() {
        let mut db = Db::create(&server, "writes3442_key").await;
        db.run(
            "CREATE SCHEMA app;
             CREATE TABLE app.items (id integer PRIMARY KEY, v numeric(5,2), c character(3));
             INSERT INTO app.items VALUES (1, 1.00, 'a');",
        )
        .await;
        let t = items();
        let types = [("v", "numeric(5,2)"), ("c", "character(3)")];
        // Spelled apart, one value in the column's type: the stored form
        // decides, not the text.
        for (column, arriving, rows) in [
            ("v", "1.004", 2),
            ("v", "1.005", 0),
            ("c", "a  ", 2),
            ("c", "b", 0),
        ] {
            let other = if column == "v" { "c" } else { "v" };
            let changes = set(vec![
                insert(
                    &t,
                    "2",
                    &[(column, Some(arriving)), (other, None)],
                    &[],
                    &types,
                ),
                unique(&t, &[column]),
            ]);
            let report = asked(&mut db.conn, &changes).await;
            assert_eq!(
                collisions(&mut db.conn, &report).await,
                rows,
                "{arriving:?}"
            );
            let ran = engine_takes(
                &mut db.conn,
                &format!(
                    "INSERT INTO app.items (id, {column}) VALUES (2, '{arriving}');
                     ALTER TABLE app.items ADD CONSTRAINT uq UNIQUE ({column});"
                ),
            )
            .await;
            assert_eq!(ran.err(), (rows > 0).then(|| "23505".to_owned()));
        }
        assert_eq!(temporary_objects(&mut db.conn).await, "0");
        db.drop().await;
    }
}

#[tokio::test]
#[ignore = "needs live PostgreSQL 16 and 18; run scripts/live-tests-pg.sh"]
async fn a_not_null_after_declared_rows_is_counted_over_the_writes() {
    for server in servers() {
        let mut db = Db::create(&server, "writes3442_not_null").await;
        db.run(
            "CREATE SCHEMA app; CREATE TABLE app.items (id integer PRIMARY KEY, note text);
             INSERT INTO app.items VALUES (1, 'x'), (2, NULL);",
        )
        .await;
        let t = items();
        for (arriving, rows) in [(None, 1), (Some("z"), 0)] {
            let changes = set(vec![
                update(&t, "2", "note", "text", "y"),
                insert(&t, "3", &[("note", arriving)], &[], &[("note", "text")]),
                tighten(&t, "note", "text"),
            ]);
            let report = asked(&mut db.conn, &changes).await;
            assert!(
                nulls_in(&report, &t.column("note")).pour.is_some(),
                "{report:#?}"
            );
            assert_eq!(nulls(&mut db.conn, &report, &t.column("note")).await, rows);
            let spelled = arriving.map_or("NULL".to_owned(), |v| format!("'{v}'"));
            let ran = engine_takes(
                &mut db.conn,
                &format!(
                    "UPDATE app.items SET note = 'y' WHERE id = 2;
                     INSERT INTO app.items (id, note) VALUES (3, {spelled});
                     ALTER TABLE app.items ALTER COLUMN note SET NOT NULL;"
                ),
            )
            .await;
            assert_eq!(ran.err(), (rows > 0).then(|| "23502".to_owned()));
        }
        assert_eq!(temporary_objects(&mut db.conn).await, "0");
        db.drop().await;
    }
}

#[tokio::test]
#[ignore = "needs live PostgreSQL 16 and 18; run scripts/live-tests-pg.sh"]
async fn a_conversion_and_declared_rows_are_both_on_the_copy() {
    for server in servers() {
        let mut db = Db::create(&server, "writes3442_converted").await;
        db.run(
            "CREATE SCHEMA app; CREATE TABLE app.items (id integer PRIMARY KEY, v numeric(8,3));
             INSERT INTO app.items VALUES (1, 1.001), (2, 2), (3, 3);",
        )
        .await;
        let t = items();
        let changes = set(vec![
            retype(&t, "v", "numeric(8,3)", "numeric(5,2)", None),
            update(&t, "2", "v", "numeric(5,2)", "1.004"),
            insert(
                &t,
                "4",
                &[("v", Some("3.000"))],
                &[],
                &[("v", "numeric(5,2)")],
            ),
            delete(&t, "3"),
            unique(&t, &["v"]),
        ]);
        let report = asked(&mut db.conn, &changes).await;
        // Rows 1 and 2; row 4 meets nothing, row 3 being gone.
        assert_eq!(collisions(&mut db.conn, &report).await, 2, "{report:#?}");
        let ran = engine_takes(
            &mut db.conn,
            "ALTER TABLE app.items ALTER COLUMN v TYPE numeric(5,2);
             UPDATE app.items SET v = '1.004' WHERE id = 2;
             INSERT INTO app.items (id, v) VALUES (4, '3.000');
             DELETE FROM app.items WHERE id = 3;
             ALTER TABLE app.items ADD CONSTRAINT uq UNIQUE (v);",
        )
        .await;
        assert_eq!(ran, Err("23505".to_owned()));
        assert_eq!(temporary_objects(&mut db.conn).await, "0");
        db.drop().await;
    }
}

#[tokio::test]
#[ignore = "needs live PostgreSQL 16 and 18; run scripts/live-tests-pg.sh"]
async fn a_row_left_to_a_literal_default_holds_it_on_the_copy() {
    for server in servers() {
        let mut db = Db::create(&server, "writes3442_default").await;
        db.run(
            "CREATE SCHEMA app; CREATE TABLE app.items (
                 id integer PRIMARY KEY,
                 code numeric(5,2) DEFAULT 1.005,
                 state character varying(3) DEFAULT 'ab'::character varying);
             INSERT INTO app.items VALUES (1, 1.01, 'zz'), (3, 2, 'zz');",
        )
        .await;
        let t = items();
        let types = [("code", "numeric(5,2)"), ("state", "character varying(3)")];
        let left_to_defaults = [("code", "1.005"), ("state", "'ab'::character varying")];
        let changes = set(vec![
            insert(&t, "2", &[], &left_to_defaults, &types),
            update_cell(
                &t,
                "3",
                "state",
                "character varying(3)",
                Cell::Default("'ab'::character varying".into()),
            ),
            unique(&t, &["code"]),
            check(&t, "ck_state", "state <> 'ab'"),
        ]);
        let report = asked(&mut db.conn, &changes).await;
        assert_eq!(collisions(&mut db.conn, &report).await, 2, "{report:#?}");
        assert_eq!(broken(&mut db.conn, &report, "ck_state").await, 2);
        let written = "INSERT INTO app.items (id) VALUES (2);
                       UPDATE app.items SET state = DEFAULT WHERE id = 3;";
        for (added, state) in [
            ("ADD CONSTRAINT uq UNIQUE (code)", "23505"),
            ("ADD CONSTRAINT ck_state CHECK (state <> 'ab')", "23514"),
        ] {
            let ran = engine_takes(
                &mut db.conn,
                &format!("{written} ALTER TABLE app.items {added};"),
            )
            .await;
            assert_eq!(ran, Err(state.to_owned()));
        }
        db.drop().await;
    }
}

#[tokio::test]
#[ignore = "needs live PostgreSQL 16 and 18; run scripts/live-tests-pg.sh"]
async fn deleted_rows_leave_every_count_after_them() {
    for server in servers() {
        let mut db = Db::create(&server, "writes3442_deleted").await;
        db.run(
            "CREATE SCHEMA app;
             CREATE TABLE app.items (id integer PRIMARY KEY, v integer, note text);
             INSERT INTO app.items VALUES (1, 1, NULL), (2, 1, 'a'), (3, -5, 'b');",
        )
        .await;
        let t = items();
        let questions = || {
            [
                check(&t, "ck_v", "v > 0"),
                unique(&t, &["v"]),
                tighten(&t, "note", "text"),
            ]
        };
        // Alone, and beside a conversion, where a copy is made anyway.
        for converted in [false, true] {
            let before: Vec<Change> = converted
                .then(|| retype(&t, "v", "integer", "bigint", None))
                .into_iter()
                .collect();
            for (deleted, expected) in [(vec!["1", "3"], [0, 0, 0]), (vec![], [1, 2, 1])] {
                let changes = set(before
                    .iter()
                    .cloned()
                    .chain(deleted.iter().map(|key| delete(&t, key)))
                    .chain(questions())
                    .collect());
                let report = asked(&mut db.conn, &changes).await;
                let found = [
                    broken(&mut db.conn, &report, "ck_v").await,
                    collisions(&mut db.conn, &report).await,
                    nulls(&mut db.conn, &report, &t.column("note")).await,
                ];
                assert_eq!(found, expected, "{converted} {deleted:?}: {report:#?}");
            }
        }
        for statement in [
            "ALTER TABLE app.items ADD CHECK (v > 0);",
            "ALTER TABLE app.items ADD UNIQUE (v);",
            "ALTER TABLE app.items ALTER COLUMN note SET NOT NULL;",
        ] {
            let ran = engine_takes(
                &mut db.conn,
                &format!("DELETE FROM app.items WHERE id IN (1, 3); {statement}"),
            )
            .await;
            assert_eq!(ran, Ok(()), "{statement}");
        }
        assert_eq!(temporary_objects(&mut db.conn).await, "0");
        db.drop().await;
    }
}

#[tokio::test]
#[ignore = "needs live PostgreSQL 16 and 18; run scripts/live-tests-pg.sh"]
async fn a_check_that_may_read_more_than_its_row_is_unchecked_after_writes() {
    for server in servers() {
        let mut db = Db::create(&server, "writes3442_beyond").await;
        db.run(
            "CREATE SCHEMA app;
             CREATE TABLE app.items (id integer PRIMARY KEY, at timestamptz);
             INSERT INTO app.items VALUES (1, '2000-01-01'), (2, '2000-01-01');",
        )
        .await;
        let t = items();
        let checks = || {
            [
                // `now()` is stable, so the engine may answer it differently.
                check(&t, "ck_past", "at <= now()"),
                check(&t, "ck_row", "items IS NOT NULL"),
            ]
        };
        let written = insert(
            &t,
            "3",
            &[("at", Some("2000-01-01"))],
            &[],
            &[("at", "timestamptz")],
        );
        let changes = set(std::iter::once(written).chain(checks()).collect());
        let report = asked(&mut db.conn, &changes).await;
        left(&report, "ck_past", "the plan writes rows first");
        left(&report, "ck_row", "the whole row");
        // Negative: with a delete alone the rows that stay answer both.
        let changes = set(std::iter::once(delete(&t, "1")).chain(checks()).collect());
        let report = asked(&mut db.conn, &changes).await;
        for name in ["ck_past", "ck_row"] {
            assert_eq!(broken(&mut db.conn, &report, name).await, 0, "{report:#?}");
        }
        db.drop().await;
    }
}

/// The reason the copy of the report's one key is not counted.
async fn stopped(conn: &mut Conn, report: &Preflight) -> String {
    match conn
        .pour(&key_copy(report))
        .await
        .expect("the copy's transaction opens and closes")
    {
        ProbeAnswer::Unchecked { reason } => reason,
        other @ (ProbeAnswer::Refused { .. }
        | ProbeAnswer::Counted { .. }
        | ProbeAnswer::Rejected { .. }
        | ProbeAnswer::AtApply) => panic!("{other:?}: {report:#?}"),
    }
}

#[tokio::test]
#[ignore = "needs live PostgreSQL 16 and 18; run scripts/live-tests-pg.sh"]
async fn what_a_copy_of_written_rows_cannot_know_is_unchecked_by_name() {
    for server in servers() {
        let mut db = Db::create(&server, "writes3442_unknown").await;
        db.run(
            "CREATE SCHEMA app;
             CREATE TYPE app.mood AS ENUM ('x', 'y');
             CREATE TABLE app.items (
                 id integer PRIMARY KEY,
                 qty integer,
                 seen timestamptz DEFAULT now(),
                 n integer GENERATED BY DEFAULT AS IDENTITY,
                 g integer GENERATED ALWAYS AS (qty * 10) STORED,
                 m app.mood,
                 short character varying(3));
             INSERT INTO app.items (id, qty, m, short) VALUES (1, 1, 'x', 'a');",
        )
        .await;
        let t = items();
        let types = [
            ("qty", "integer"),
            ("seen", "timestamptz"),
            ("m", "app.mood"),
            ("short", "character varying(3)"),
        ];
        let arriving = || {
            insert(
                &t,
                "2",
                &[("qty", Some("2")), ("m", Some("y")), ("short", Some("b"))],
                &[("seen", "now()")],
                &types,
            )
        };
        let twice = add(
            &t,
            "twice",
            "integer",
            ValueSource::Generated(Generated {
                expression: "qty * 2".into(),
                stored: true,
            }),
        );
        let changes = set(vec![
            twice,
            arriving(),
            check(&t, "ck_seen", "seen IS NOT NULL"),
            check(&t, "ck_n", "n > 0"),
            check(&t, "ck_g", "g > 0"),
            check(&t, "ck_twice", "twice > 0"),
        ]);
        let report = asked(&mut db.conn, &changes).await;
        for (name, why) in [
            ("ck_seen", "not known to give the same value again"),
            ("ck_n", "the engine assigns it"),
            ("ck_g", "generated column"),
            ("ck_twice", "computed from values the plan writes"),
        ] {
            left(&report, name, why);
        }
        // A label the plan renames and reuses would be written as another.
        let relabel = |from: &str, to: &str| {
            Change::TypeValue(TypeValueChange::RenameEnumValue {
                uid: "y_000001".parse().unwrap(),
                name: "app.mood".parse().unwrap(),
                from: from.into(),
                to: to.into(),
                ordinal: 0,
                retained: Vec::new(),
                definition: Box::new(pbps_model::ManagedType::Enum {
                    values: vec!["y".into(), "z".into()],
                }),
            })
        };
        let changes = set(vec![
            relabel("y", "z"),
            relabel("x", "y"),
            arriving(),
            unique(&t, &["m"]),
        ]);
        let report = asked(&mut db.conn, &changes).await;
        unasked(&report, "renames labels of an enum the plan writes");

        // Over the bound, and a write the copy itself refuses: unchecked when
        // the copy is made, never a count and never the data's refusal.
        let changes = set(vec![arriving(), unique(&t, &["qty"])]);
        let report = asked_bounded(&mut db.conn, &changes, Some(0)).await;
        db.run("ANALYZE app.items").await;
        let why = stopped(&mut db.conn, &report).await;
        assert!(why.contains("max_preflight_copy_mb"), "{why}");
        let long = insert(
            &t,
            "2",
            &[("qty", Some("2")), ("short", Some("abcd"))],
            &[("seen", "now()")],
            &types,
        );
        let changes = set(vec![long, unique(&t, &["short"])]);
        let report = asked(&mut db.conn, &changes).await;
        let why = stopped(&mut db.conn, &report).await;
        assert!(why.contains("22001"), "{why}");
        assert_eq!(temporary_objects(&mut db.conn).await, "0");
        db.drop().await;
    }
}

#[tokio::test]
#[ignore = "needs live PostgreSQL 16 and 18; run scripts/live-tests-pg.sh"]
async fn a_written_domain_value_is_checked_on_the_row_path() {
    for server in servers() {
        let mut db = Db::create(&server, "writes3442_path").await;
        // `f`'s body names `g` without its schema, which only the write path
        // of the table's schema resolves.
        db.run(
            "CREATE SCHEMA app; SET search_path = app;
             CREATE FUNCTION g(v text) RETURNS boolean LANGUAGE sql IMMUTABLE AS 'SELECT true';
             CREATE FUNCTION f(v text) RETURNS boolean LANGUAGE sql IMMUTABLE AS 'SELECT g(v)';
             CREATE DOMAIN code AS text CHECK (app.f(VALUE));
             CREATE TABLE items (id integer PRIMARY KEY, c code);
             INSERT INTO items VALUES (1, 'a');
             SET search_path = '';",
        )
        .await;
        let t = items();
        let changes = set(vec![
            insert(&t, "2", &[("c", Some("a"))], &[], &[("c", "app.code")]),
            unique(&t, &["c"]),
        ]);
        let report = asked(&mut db.session().await, &changes).await;
        // A session that ran the check before keeps the function it inlined,
        // so each pour is in one that has not.
        assert_eq!(
            collisions(&mut db.session().await, &report).await,
            2,
            "{report:#?}"
        );
        let mut bare = key_copy(&report);
        bare.then.retain(|s| !s.starts_with("SET search_path"));
        let mut fresh = db.session().await;
        match fresh.pour(&bare).await.expect("the transaction closes") {
            ProbeAnswer::Unchecked { reason } => {
                assert!(reason.contains("42883"), "{reason}")
            }
            other @ (ProbeAnswer::Refused { .. }
            | ProbeAnswer::Counted { .. }
            | ProbeAnswer::Rejected { .. }
            | ProbeAnswer::AtApply) => panic!("{other:?}: without the path `g` is not found"),
        }
        let ran = engine_takes(
            &mut db.session().await,
            "SET search_path = app, pg_temp;
             INSERT INTO app.items (id, c) VALUES (2, 'a');
             ALTER TABLE app.items ADD CONSTRAINT uq UNIQUE (c);",
        )
        .await;
        assert_eq!(ran, Err("23505".to_owned()));
        db.drop().await;
    }
}

#[tokio::test]
#[ignore = "needs live PostgreSQL 16 and 18; run scripts/live-tests-pg.sh"]
async fn rows_spread_over_pages_take_each_planned_insert_once() {
    for server in servers() {
        let mut db = Db::create(&server, "writes3442_pages").await;
        db.run(
            "CREATE SCHEMA app;
             CREATE TABLE app.items (id integer PRIMARY KEY, v integer) WITH (fillfactor = 10);
             INSERT INTO app.items SELECT g, g FROM pg_catalog.generate_series(1, 2000) AS g;",
        )
        .await;
        let t = items();
        let converted = || retype(&t, "v", "integer", "bigint", None);
        let changes = set(vec![
            converted(),
            insert(&t, "5000", &[("v", Some("-1"))], &[], &[("v", "bigint")]),
            check(&t, "ck_v", "v > 0"),
        ]);
        let report = asked(&mut db.conn, &changes).await;
        // Cut to one page a batch: a written copy is one batch whatever that
        // says, or the insert would be counted once in each.
        let mut pour = *of_check(&report, "ck_v").pour.clone().expect("poured");
        pour.batches = pour.batches.replace("65536", "1");
        assert_eq!(conn_batches(&mut db.conn, &pour.batches).await, 1);
        assert_eq!(
            db.conn.pour(&pour).await.unwrap(),
            ProbeAnswer::Counted {
                totals: vec![1],
                complete: true
            }
        );
        // Deletes alone stay in batches, and take their row out of its own.
        db.run("UPDATE app.items SET v = -1 WHERE id = 2000").await;
        let changes = set(vec![
            converted(),
            delete(&t, "2000"),
            check(&t, "ck_v", "v > 0"),
        ]);
        let report = asked(&mut db.conn, &changes).await;
        let mut pour = *of_check(&report, "ck_v").pour.clone().expect("poured");
        pour.batches = pour.batches.replace("65536", "1");
        assert!(conn_batches(&mut db.conn, &pour.batches).await > 3);
        assert_eq!(
            db.conn.pour(&pour).await.unwrap(),
            ProbeAnswer::Counted {
                totals: vec![0],
                complete: true
            }
        );
        db.drop().await;
    }
}

async fn conn_batches(conn: &mut Conn, batches: &str) -> usize {
    conn.query(batches).await.expect("the batches").len()
}

#[tokio::test]
#[ignore = "needs live PostgreSQL 16 and 18; run scripts/live-tests-pg.sh"]
async fn a_question_a_referential_action_reaches_is_unchecked() {
    for server in servers() {
        let mut db = Db::create(&server, "writes3442_cascade").await;
        db.run(
            "CREATE SCHEMA app;
             CREATE TABLE app.q (id integer PRIMARY KEY, code integer UNIQUE, name text);
             CREATE TABLE app.items (id integer PRIMARY KEY, qcode integer UNIQUE
                 REFERENCES app.q (code) ON UPDATE CASCADE ON DELETE CASCADE);
             CREATE TABLE app.far (id integer PRIMARY KEY, icode integer
                 REFERENCES app.items (qcode) ON UPDATE SET NULL);
             INSERT INTO app.q VALUES (1, 1, 'a'), (9, 9, 'z');
             INSERT INTO app.items VALUES (1, 1);
             INSERT INTO app.far VALUES (1, 1);",
        )
        .await;
        let q = TableName::new("app", "q");
        let t = items();
        let far = TableName::new("app", "far");
        let code = || update(&q, "1", "code", "integer", "2");
        let why = "a referential action of the planned updates";
        // The stored rows would be counted wrongly both ways: passing where
        // the engine refuses, and refusing where it takes the plan.
        for (predicate, taken) in [("qcode <> 2", false), ("qcode <> 1", true)] {
            let changes = set(vec![code(), check(&t, "ck_qcode", predicate)]);
            let report = asked(&mut db.conn, &changes).await;
            left(&report, "ck_qcode", why);
            let ran = engine_takes(
                &mut db.conn,
                &format!(
                    "UPDATE app.q SET code = 2 WHERE id = 1;
                     ALTER TABLE app.items ADD CONSTRAINT ck_qcode CHECK ({predicate});"
                ),
            )
            .await;
            assert_eq!(ran.is_ok(), taken, "{predicate}: {ran:?}");
        }
        // Through a second key, on a table the plan writes nothing of.
        let changes = set(vec![code(), tighten(&far, "icode", "integer")]);
        let report = asked(&mut db.conn, &changes).await;
        assert!(
            report
                .unchecked
                .iter()
                .any(|u| u.description.contains("app.far.icode") && u.reason.contains(why)),
            "{report:#?}"
        );
        let ran = engine_takes(
            &mut db.conn,
            "UPDATE app.q SET code = 2 WHERE id = 1;
             ALTER TABLE app.far ALTER COLUMN icode SET NOT NULL;",
        )
        .await;
        assert_eq!(ran, Err("23502".to_owned()));
        // Negative: a delete beside `ON DELETE CASCADE`, which the plan's own
        // statement refuses while a row references the parent, and an update
        // of a column no key references.
        for changes in [
            vec![delete(&q, "9")],
            vec![update(&q, "1", "name", "text", "b")],
        ] {
            let all = changes
                .into_iter()
                .chain([check(&t, "ck_qcode", "qcode <> 1")])
                .collect();
            let report = asked(&mut db.conn, &set(all)).await;
            assert_eq!(
                broken(&mut db.conn, &report, "ck_qcode").await,
                1,
                "{report:#?}"
            );
        }
        db.drop().await;
    }
}

#[tokio::test]
#[ignore = "needs live PostgreSQL 16 and 18; run scripts/live-tests-pg.sh"]
async fn a_question_a_generated_columns_action_reaches_is_unchecked() {
    for server in servers() {
        let mut db = Db::create(&server, "writes3442_computed").await;
        // `q.code` and `mid.g` are referenced and no statement assigns them.
        db.run(
            "CREATE SCHEMA app;
             CREATE TABLE app.q (id integer PRIMARY KEY, qty integer,
                 code integer GENERATED ALWAYS AS (qty * 10) STORED UNIQUE);
             CREATE TABLE app.items (id integer PRIMARY KEY,
                 ref integer REFERENCES app.q (code) ON UPDATE CASCADE,
                 g integer GENERATED ALWAYS AS (ref + 1) STORED UNIQUE);
             CREATE TABLE app.far (id integer PRIMARY KEY,
                 ref integer REFERENCES app.items (g) ON UPDATE CASCADE);
             CREATE TABLE app.p (id integer PRIMARY KEY, qty integer, code integer UNIQUE);
             CREATE TABLE app.kept (id integer PRIMARY KEY,
                 ref integer REFERENCES app.p (code) ON UPDATE CASCADE);
             INSERT INTO app.q (id, qty) VALUES (1, 1);
             INSERT INTO app.items (id, ref) VALUES (1, 10);
             INSERT INTO app.far VALUES (1, 11);
             INSERT INTO app.p VALUES (1, 1, 10);
             INSERT INTO app.kept VALUES (1, 10);",
        )
        .await;
        let quantity =
            |table: &str| update(&TableName::new("app", table), "1", "qty", "integer", "3");
        for table in ["items", "far"] {
            let t = TableName::new("app", table);
            let changes = set(vec![quantity("q"), check(&t, "ck_ref", "ref < 25")]);
            let report = asked(&mut db.conn, &changes).await;
            left(
                &report,
                "ck_ref",
                "a referential action of the planned updates",
            );
            let ran = engine_takes(
                &mut db.conn,
                &format!(
                    "UPDATE app.q SET qty = 3 WHERE id = 1;
                     ALTER TABLE app.{table} ADD CONSTRAINT ck_ref CHECK (ref < 25);"
                ),
            )
            .await;
            assert_eq!(ran, Err("23514".to_owned()), "{table}");
        }
        // Negative: a referenced column that is neither computed nor assigned.
        let kept = TableName::new("app", "kept");
        let changes = set(vec![quantity("p"), check(&kept, "ck_ref", "ref < 25")]);
        let report = asked(&mut db.conn, &changes).await;
        assert_eq!(
            broken(&mut db.conn, &report, "ck_ref").await,
            0,
            "{report:#?}"
        );
        let ran = engine_takes(
            &mut db.conn,
            "UPDATE app.p SET qty = 3 WHERE id = 1;
             ALTER TABLE app.kept ADD CONSTRAINT ck_ref CHECK (ref < 25);",
        )
        .await;
        assert_eq!(ran, Ok(()));
        db.drop().await;
    }
}

#[tokio::test]
#[ignore = "needs live PostgreSQL 16 and 18; run scripts/live-tests-pg.sh"]
async fn a_keyed_copy_an_event_trigger_would_see_is_unchecked() {
    for server in servers() {
        let mut db = Db::create(&server, "writes3442_index").await;
        db.run(
            "CREATE SCHEMA app; CREATE TABLE app.items (id integer PRIMARY KEY, qty integer);
             INSERT INTO app.items VALUES (1, 5), (2, -1);
             CREATE FUNCTION app.seen() RETURNS event_trigger LANGUAGE plpgsql
                 AS 'BEGIN END';",
        )
        .await;
        let t = items();
        // The update finds its row by key; the insert finds none.
        let updated = set(vec![
            update(&t, "2", "qty", "integer", "3"),
            check(&t, "ck_qty", "qty > 0"),
        ]);
        let inserted = set(vec![
            insert(&t, "3", &[("qty", Some("-7"))], &[], &[("qty", "integer")]),
            check(&t, "ck_qty", "qty > 0"),
        ]);
        let report = asked(&mut db.conn, &updated).await;
        assert_eq!(broken(&mut db.conn, &report, "ck_qty").await, 0);
        db.run(
            "CREATE EVENT TRIGGER indexes ON ddl_command_end
                 WHEN TAG IN ('CREATE INDEX') EXECUTE FUNCTION app.seen();",
        )
        .await;
        let pour = of_check(&report, "ck_qty").pour.clone().expect("poured");
        match db.conn.pour(&pour).await.expect("the transaction closes") {
            ProbeAnswer::Unchecked { reason } => {
                assert!(reason.contains("event trigger"), "{reason}")
            }
            other @ (ProbeAnswer::Refused { .. }
            | ProbeAnswer::Counted { .. }
            | ProbeAnswer::Rejected { .. }
            | ProbeAnswer::AtApply) => panic!("{other:?}: the trigger would run"),
        }
        // Negative: a copy nothing looks a row up in makes no index.
        let report = asked(&mut db.conn, &inserted).await;
        assert_eq!(broken(&mut db.conn, &report, "ck_qty").await, 2);
        assert_eq!(temporary_objects(&mut db.conn).await, "0");
        db.drop().await;
    }
}

#[tokio::test]
#[ignore = "needs live PostgreSQL 16 and 18; run scripts/live-tests-pg.sh"]
async fn a_question_a_partition_tree_reaches_is_unchecked() {
    const ACTION: &str = "a referential action of the planned updates";
    const ROUTED: &str = "another relation of its partition tree";
    for server in servers() {
        let mut db = Db::create(&server, "writes3442_tree").await;
        db.run(
            "CREATE SCHEMA app;
             CREATE TABLE app.q (id integer PRIMARY KEY, code integer UNIQUE);
             -- A partition with a key of its own, and a key referencing its parent.
             CREATE TABLE app.own (id integer, ref integer, UNIQUE (id, ref))
                 PARTITION BY LIST (id);
             CREATE TABLE app.own1 PARTITION OF app.own FOR VALUES IN (1);
             ALTER TABLE app.own1 ADD FOREIGN KEY (ref) REFERENCES app.q (code) ON UPDATE CASCADE;
             CREATE TABLE app.down (id integer PRIMARY KEY, pid integer, ref integer,
                 FOREIGN KEY (pid, ref) REFERENCES app.own (id, ref) ON UPDATE CASCADE);
             -- A key referencing one partition of a table an action reaches.
             CREATE TABLE app.p (id integer,
                 ref integer REFERENCES app.q (code) ON UPDATE CASCADE) PARTITION BY LIST (id);
             CREATE TABLE app.p1 PARTITION OF app.p FOR VALUES IN (1);
             CREATE UNIQUE INDEX p1_ref ON app.p1 (ref);
             CREATE TABLE app.onleaf (id integer PRIMARY KEY,
                 ref integer REFERENCES app.p1 (ref) ON UPDATE CASCADE);
             -- A key referencing one partition of a table the plan updates.
             CREATE TABLE app.h (id integer PRIMARY KEY, ref integer) PARTITION BY LIST (id);
             CREATE TABLE app.h1 PARTITION OF app.h FOR VALUES IN (1);
             CREATE UNIQUE INDEX h1_ref ON app.h1 (ref);
             CREATE TABLE app.onh (id integer PRIMARY KEY,
                 ref integer REFERENCES app.h1 (ref) ON UPDATE CASCADE);
             -- A row written to a parent lands in a partition.
             CREATE TABLE app.g (id integer PRIMARY KEY, ref integer) PARTITION BY LIST (id);
             CREATE TABLE app.g1 PARTITION OF app.g FOR VALUES IN (1);
             INSERT INTO app.q VALUES (1, 1);
             INSERT INTO app.own VALUES (1, 1);
             INSERT INTO app.down VALUES (1, 1, 1);
             INSERT INTO app.p VALUES (1, 1);
             INSERT INTO app.onleaf VALUES (1, 1);
             INSERT INTO app.h VALUES (1, 1);
             INSERT INTO app.onh VALUES (1, 1);",
        )
        .await;
        let app = |name: &str| TableName::new("app", name);
        let code = || update(&app("q"), "1", "code", "integer", "30");
        let reference = || update(&app("h"), "1", "ref", "integer", "30");
        let arriving = || {
            insert(
                &app("g"),
                "1",
                &[("ref", Some("30"))],
                &[],
                &[("ref", "integer")],
            )
        };
        const CODE: &str = "UPDATE app.q SET code = 30 WHERE id = 1";
        const REF: &str = "UPDATE app.h SET ref = 30 WHERE id = 1";
        const ARRIVING: &str = "INSERT INTO app.g (id, ref) VALUES (1, 30)";
        for (table, written, runs, why) in [
            ("own", code(), CODE, ACTION),
            ("down", code(), CODE, ACTION),
            ("onleaf", code(), CODE, ACTION),
            ("onh", reference(), REF, ACTION),
            ("g1", arriving(), ARRIVING, ROUTED),
        ] {
            let changes = set(vec![written, check(&app(table), "ck", "ref < 25")]);
            let report = asked(&mut db.conn, &changes).await;
            left(&report, "ck", why);
            let ran = engine_takes(
                &mut db.conn,
                &format!("{runs}; ALTER TABLE app.{table} ADD CONSTRAINT ck CHECK (ref < 25);"),
            )
            .await;
            assert_eq!(ran, Err("23514".to_owned()), "{table}");
        }
        // Negative: the written parent's own rows are on its copy, and a table
        // no key or tree joins to the write keeps its count.
        for (table, expression, written, broke) in [
            ("g", "ref < 25", arriving(), 1),
            ("q", "code < 25", reference(), 0),
        ] {
            let changes = set(vec![written, check(&app(table), "ck", expression)]);
            let report = asked(&mut db.conn, &changes).await;
            assert_eq!(
                broken(&mut db.conn, &report, "ck").await,
                broke,
                "{table}: {report:#?}"
            );
        }
        assert_eq!(temporary_objects(&mut db.conn).await, "0");
        db.drop().await;
    }
}

#[tokio::test]
#[ignore = "needs live PostgreSQL 16 and 18; run scripts/live-tests-pg.sh"]
async fn a_question_after_a_write_that_fires_a_trigger_is_unchecked() {
    for server in servers() {
        let mut db = Db::create(&server, "writes3442_trigger").await;
        db.run(
            "CREATE SCHEMA app;
             CREATE TABLE app.changed (id integer PRIMARY KEY, code integer);
             CREATE TABLE app.elsewhere (id integer PRIMARY KEY, code integer);
             CREATE TABLE app.afterwards (id integer PRIMARY KEY, code integer);
             CREATE TABLE app.dropping (id integer PRIMARY KEY, code integer);
             CREATE TABLE app.quiet (id integer PRIMARY KEY, code integer);
             CREATE TABLE app.log (code integer);
             CREATE FUNCTION app.bump() RETURNS trigger LANGUAGE plpgsql
                 AS 'BEGIN NEW.code := 7; RETURN NEW; END';
             CREATE FUNCTION app.spill() RETURNS trigger LANGUAGE plpgsql
                 AS 'BEGIN INSERT INTO app.log VALUES (30); RETURN NEW; END';
             CREATE FUNCTION app.swallow() RETURNS trigger LANGUAGE plpgsql
                 AS 'BEGIN RETURN NULL; END';
             CREATE TRIGGER tg BEFORE INSERT ON app.changed
                 FOR EACH ROW EXECUTE FUNCTION app.bump();
             CREATE TRIGGER tg BEFORE INSERT ON app.elsewhere
                 FOR EACH ROW EXECUTE FUNCTION app.spill();
             CREATE TRIGGER tg AFTER INSERT ON app.afterwards
                 FOR EACH ROW EXECUTE FUNCTION app.spill();
             CREATE TRIGGER tg BEFORE INSERT ON app.dropping
                 FOR EACH ROW EXECUTE FUNCTION app.swallow();",
        )
        .await;
        let app = |name: &str| TableName::new("app", name);
        // (the written table, its arriving code, the asked table, the check,
        // and what the engine says)
        for (written, code, table, expression, engine) in [
            ("changed", "1", "changed", "code < 5", Err("23514")),
            ("elsewhere", "1", "log", "code < 25", Err("23514")),
            ("afterwards", "1", "log", "code < 25", Err("23514")),
            // Counted on the copy, the dropped row would refuse the plan.
            ("dropping", "-1", "dropping", "code > 0", Ok(())),
        ] {
            let row = insert(
                &app(written),
                "1",
                &[("code", Some(code))],
                &[],
                &[("code", "integer")],
            );
            let changes = set(vec![row, check(&app(table), "ck", expression)]);
            let report = asked(&mut db.conn, &changes).await;
            left(&report, "ck", "a trigger of a table the plan writes");
            let ran = engine_takes(
                &mut db.conn,
                &format!(
                    "INSERT INTO app.{written} (id, code) VALUES (1, {code});
                     ALTER TABLE app.{table} ADD CONSTRAINT ck CHECK ({expression});"
                ),
            )
            .await;
            assert_eq!(ran, engine.map_err(str::to_owned), "{written}");
        }
        // Negative: a write that reaches no trigger is counted.
        let row = insert(
            &app("quiet"),
            "1",
            &[("code", Some("-1"))],
            &[],
            &[("code", "integer")],
        );
        let changes = set(vec![row, check(&app("quiet"), "ck", "code > 0")]);
        let report = asked(&mut db.conn, &changes).await;
        assert_eq!(broken(&mut db.conn, &report, "ck").await, 1, "{report:#?}");
        assert_eq!(temporary_objects(&mut db.conn).await, "0");
        db.drop().await;
    }
}

#[tokio::test]
#[ignore = "needs live PostgreSQL 16 and 18; run scripts/live-tests-pg.sh"]
async fn a_delete_whose_reference_a_trigger_removes_is_left_to_apply() {
    const REFERENCES: &str = "still reference";
    for server in servers() {
        let mut db = Db::create(&server, "writes3442_release").await;
        db.run(
            "CREATE SCHEMA app;
             CREATE TABLE app.parent (id integer PRIMARY KEY);
             CREATE TABLE app.q (id integer PRIMARY KEY, code integer UNIQUE);
             CREATE TABLE app.child (id integer PRIMARY KEY,
                 ref integer REFERENCES app.parent
                             REFERENCES app.q (code) ON UPDATE SET NULL);
             CREATE TABLE app.items (id integer PRIMARY KEY, qty integer);
             INSERT INTO app.parent VALUES (1);
             INSERT INTO app.q VALUES (1, 1);
             INSERT INTO app.child VALUES (1, 1);
             INSERT INTO app.items VALUES (1, 1);
             CREATE FUNCTION app.release() RETURNS trigger LANGUAGE plpgsql
                 AS 'BEGIN UPDATE app.child SET ref = NULL; RETURN NEW; END';
             CREATE TRIGGER tg AFTER UPDATE ON app.items
                 FOR EACH ROW EXECUTE FUNCTION app.release();",
        )
        .await;
        // A trigger removes the reference, or another key's action does.
        let released = [
            (
                update(&items(), "1", "qty", "integer", "2"),
                "a trigger of a table",
            ),
            (
                update(&TableName::new("app", "q"), "1", "code", "integer", "2"),
                "a referential action",
            ),
        ];
        let deleted = delete(&TableName::new("app", "parent"), "1");
        // Apply's own statements, the delete's guard among them.
        let emitted = |changes: &[&Change]| -> Vec<String> {
            changes
                .iter()
                .flat_map(|change| {
                    pbps_pg::Postgres::new()
                        .fixture_emit(change, Default::default())
                        .expect("emit")
                })
                .map(|statement| statement.sql)
                .collect()
        };

        for (released, why) in &released {
            let report = asked(&mut db.conn, &set(vec![released.clone(), deleted.clone()])).await;
            assert!(
                report
                    .probes
                    .iter()
                    .all(|p| !p.description.contains(REFERENCES)),
                "{report:#?}"
            );
            assert!(
                report.unchecked.iter().any(|u| u.reason.contains(why)),
                "{why}: {report:#?}"
            );
            // The refusal of a child the session cannot see is still asked,
            // and nothing is hidden here.
            let hidden: Vec<_> = report
                .probes
                .iter()
                .filter(|p| p.description.contains("this session cannot count"))
                .cloned()
                .collect();
            assert_eq!(measure(&mut db.conn, &hidden).await[0].1, 0, "{report:#?}");
            db.run("BEGIN").await;
            for statement in emitted(&[released, &deleted]) {
                db.conn.execute(&statement).await.expect("the plan applies");
            }
            db.run("ROLLBACK").await;
        }

        // Negative: with nothing before it the reference is counted, and the
        // delete's guard refuses the row.
        let report = asked(&mut db.conn, &set(vec![deleted.clone()])).await;
        let counted: Vec<_> = report
            .probes
            .iter()
            .filter(|p| p.description.contains(REFERENCES))
            .cloned()
            .collect();
        assert_eq!(measure(&mut db.conn, &counted).await[0].1, 1, "{report:#?}");
        db.run("BEGIN").await;
        for statement in emitted(&[&deleted]) {
            db.conn
                .execute(&statement)
                .await
                .expect_err("the row is referenced");
        }
        db.run("ROLLBACK").await;
        db.drop().await;
    }
}
