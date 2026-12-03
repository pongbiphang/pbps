//! A GiST index and a key collation through the whole tool (#2448 PR B,
//! DEC-2448.2): the pull writes them, the round trip ends in an empty plan,
//! an option-only change is an `ALTER INDEX`, a collation change replaces the
//! index behind `--allow destructive` alone (an index holds no data, so no
//! other approval), and a declaration the engine would refuse never reaches it.
//! Each case runs on both pinned engines.
use super::{
    Demo, OwnDatabase, approved_apply, code, on_server, scalar, server, stderr, stdout, succeeds,
};

fn servers(mut check: impl FnMut(&str)) {
    for variable in ["PBPS_TEST_PG_OLD_DB", "PBPS_TEST_PG_DB"] {
        check(&std::env::var(variable).expect(variable));
    }
}

const SETUP: &str = "CREATE SCHEMA app; \
    CREATE TABLE app.booking (id integer PRIMARY KEY, starts integer NOT NULL, \
      ends integer NOT NULL, note text, active boolean, label text, doc tsvector); \
    CREATE INDEX ix_span ON app.booking USING gist (int4range(starts, ends, '[)')) \
      INCLUDE (note) WITH (fillfactor = 70) WHERE active; \
    CREATE INDEX ix_doc ON app.booking USING gist (doc); \
    CREATE INDEX ix_label ON app.booking (label COLLATE \"C\")";

#[test]
#[ignore = "needs PostgreSQL 18 and 16; set PBPS_TEST_PG_DB and PBPS_TEST_PG_OLD_DB"]
fn a_gist_index_and_a_key_collation_round_trip_change_and_replace_through_the_tool() {
    let _ = server();
    servers(|url| {
        let own = OwnDatabase::new(url, "gist-round-trip");
        let connection = own.connection();
        on_server(connection, SETUP);
        let d = Demo::new("gist-round-trip");
        succeeds(d.run(&["pull", "--db", connection]));
        let path = d.dir.join("schema/app.booking.yml");
        let table = std::fs::read_to_string(&path).unwrap();
        for held in ["method: gist", "collation: C", "fillfactor", "int4range("] {
            assert!(table.contains(held), "the pull writes `{held}`:\n{table}");
        }
        d.commit();
        succeeds(d.run(&["baseline", "--db", connection, "--reason", "adopt"]));
        succeeds(d.run(&["validate"]));
        let next = succeeds(d.run(&["plan", "--db", connection]));
        assert!(stdout(&next).contains("No changes"), "{}", stdout(&next));

        // An option-only change is the `ALTER INDEX`, with no rebuild and no
        // destructive risk.
        let plan = d.dir.join("plan.json");
        std::fs::write(&path, table.replace("fillfactor: 70", "fillfactor: 80")).unwrap();
        d.commit();
        let sql = d.dir.join("plan.sql");
        succeeds(d.run(&[
            "plan",
            "--db",
            connection,
            "--out",
            plan.to_str().unwrap(),
            "--sql",
            sql.to_str().unwrap(),
        ]));
        let script = std::fs::read_to_string(&sql).unwrap();
        assert!(
            script.contains("ALTER INDEX \"app\".\"ix_span\" SET")
                && !script.contains("DROP INDEX")
                && !script.contains("CREATE INDEX"),
            "{script}"
        );
        succeeds(approved_apply(&d, connection, &plan, &[]));
        assert_eq!(
            scalar(
                connection,
                "SELECT count(*) FROM pg_class WHERE relname = 'ix_span' \
                 AND reloptions @> ARRAY['fillfactor=80']"
            ),
            1
        );
        let next = succeeds(d.run(&["plan", "--db", connection]));
        assert!(stdout(&next).contains("No changes"), "{}", stdout(&next));

        // A collation change is a replacement: refused without
        // `--allow destructive`, applied with it and nothing more.
        let table = std::fs::read_to_string(&path).unwrap();
        std::fs::write(&path, table.replace("collation: C", "collation: POSIX")).unwrap();
        d.commit();
        succeeds(d.run(&["plan", "--db", connection, "--out", plan.to_str().unwrap()]));
        let refused = approved_apply(&d, connection, &plan, &[]);
        assert_ne!(
            code(&refused),
            0,
            "{}{}",
            stdout(&refused),
            stderr(&refused)
        );
        assert!(
            format!("{}{}", stdout(&refused), stderr(&refused)).contains("destructive"),
            "{}{}",
            stdout(&refused),
            stderr(&refused)
        );
        assert_eq!(
            scalar(
                connection,
                "SELECT count(*) FROM pg_index i JOIN pg_collation c \
                   ON c.oid = i.indcollation[0] \
                  WHERE i.indexrelid = 'app.ix_label'::regclass AND c.collname = 'C'"
            ),
            1,
            "a refused apply changes nothing"
        );
        succeeds(approved_apply(
            &d,
            connection,
            &plan,
            &["--allow", "destructive"],
        ));
        assert_eq!(
            scalar(
                connection,
                "SELECT count(*) FROM pg_index i JOIN pg_collation c \
                   ON c.oid = i.indcollation[0] \
                  WHERE i.indexrelid = 'app.ix_label'::regclass AND c.collname = 'POSIX'"
            ),
            1
        );
        let next = succeeds(d.run(&["plan", "--db", connection]));
        assert!(stdout(&next).contains("No changes"), "{}", stdout(&next));
        succeeds(d.run(&["verify", "--db", connection]));
    });
}

/// A declaration the engine would refuse is refused at `validate`, by name, and
/// never reaches it: a column with no GiST class, `inet` without its class, a
/// collation on an expression, `default`, and a collation of another schema.
#[test]
#[ignore = "needs PostgreSQL 18 and 16; set PBPS_TEST_PG_DB and PBPS_TEST_PG_OLD_DB"]
fn a_declaration_the_engine_would_refuse_is_refused_by_name_before_it_reaches_it() {
    let _ = server();
    let d = Demo::new("gist-refusals");
    let write = |indexes: &str| {
        std::fs::create_dir_all(d.dir.join("schema")).unwrap();
        std::fs::write(
            d.dir.join("schema/app.t.yml"),
            format!(
                "table: app.t\ncolumns:\n  id: {{type: integer}}\n  n: {{type: integer}}\n  \
                 ip: {{type: inet}}\n  label: {{type: text}}\nindexes:\n{indexes}"
            ),
        )
        .unwrap();
    };
    for (indexes, expected) in [
        (
            "  ix:\n    method: gist\n    columns: [n]\n",
            "`opclass: SCHEMA.gist_int4_ops`",
        ),
        (
            "  ix:\n    method: gist\n    columns: [ip]\n",
            "needs the class `inet_ops`",
        ),
        (
            "  ix:\n    keys:\n      - {expression: \"lower(label)\", collation: C}\n",
            "column key only",
        ),
        (
            "  ix:\n    keys:\n      - {column: label, collation: default}\n",
            "leave it out",
        ),
        (
            "  ix:\n    keys:\n      - {column: label, collation: other.mine}\n",
            "another schema",
        ),
        (
            "  ix:\n    method: gist\n    unique: true\n    keys:\n      - {expression: \"int4range(n, n)\"}\n",
            "cannot be unique",
        ),
    ] {
        write(indexes);
        let out = d.run(&["validate"]);
        assert_eq!(code(&out), 2, "{indexes}: {}{}", stdout(&out), stderr(&out));
        let said = format!("{}{}", stdout(&out), stderr(&out));
        assert!(said.contains(expected), "{indexes}: {said}");
    }
    // Control: the same table with a held index validates.
    write("  ix:\n    method: gist\n    keys:\n      - {expression: \"int4range(n, n)\"}\n");
    succeeds(d.run(&["validate"]));
}

/// The table of the next test, and the objects on it whose key is an expression
/// under an engine default class that stores another type (`gtsvector`, `bigint`,
/// `box`, `anyrange`): the index's own attribute no longer says what the
/// expression returns, so the default has to be known from the class.
const STORED_TABLE: &str = "CREATE SCHEMA app; \
    CREATE TABLE app.shape (id integer PRIMARY KEY, label text, x float8, y float8, r float8, \
      a integer, b integer, ip inet)";
const STORED_OBJECTS: &str = "\
    CREATE INDEX ix_doc ON app.shape USING gist (to_tsvector('english'::regconfig, label)); \
    CREATE INDEX ix_query ON app.shape USING gist (plainto_tsquery('english'::regconfig, label)); \
    CREATE INDEX ix_point ON app.shape USING gist (point(x, y)); \
    CREATE INDEX ix_polygon ON app.shape USING gist (polygon(circle(point(x, y), r))); \
    CREATE INDEX ix_multi ON app.shape USING gist (int4multirange(int4range(a, b))); \
    CREATE INDEX ix_net ON app.shape USING gist (network(ip) inet_ops); \
    ALTER TABLE app.shape ADD CONSTRAINT no_circle \
      EXCLUDE USING gist (circle(point(x, y), r) WITH &&)";
const STORED_DECLARED: &str = r#"indexes:
  ix_doc:
    method: gist
    keys:
      - {expression: "to_tsvector('english'::regconfig, label)"}
  ix_query:
    method: gist
    keys:
      - {expression: "plainto_tsquery('english'::regconfig, label)"}
  ix_point:
    method: gist
    keys:
      - {expression: "point(x, y)"}
  ix_polygon:
    method: gist
    keys:
      - {expression: "polygon(circle(point(x, y), r))"}
  ix_multi:
    method: gist
    keys:
      - {expression: "int4multirange(int4range(a, b))"}
  ix_net:
    method: gist
    keys:
      - {expression: "network(ip)", opclass: inet_ops}
exclude:
  no_circle:
    method: gist
    keys:
      - {expression: "circle(point(x, y), r)", operator: "&&"}
"#;
/// How many of the seven objects the engine built on the class meant for it.
const STORED_CLASSES: &str = "SELECT count(*) FROM pg_index i \
    JOIN pg_class c ON c.oid = i.indexrelid \
    JOIN pg_opclass o ON o.oid = i.indclass[0] \
   WHERE i.indrelid = 'app.shape'::regclass AND (c.relname, o.opcname::text) IN ( \
     ('ix_doc', 'tsvector_ops'), ('ix_query', 'tsquery_ops'), ('ix_point', 'point_ops'), \
     ('ix_polygon', 'poly_ops'), ('ix_multi', 'multirange_ops'), ('ix_net', 'inet_ops'), \
     ('no_circle', 'circle_ops'))";

#[test]
#[ignore = "needs PostgreSQL 18 and 16; set PBPS_TEST_PG_DB and PBPS_TEST_PG_OLD_DB"]
fn an_expression_key_under_a_default_class_storing_another_type_round_trips() {
    let _ = server();
    servers(|url| {
        // Made natively, then pulled: no class is written but the one that was.
        let own = OwnDatabase::new(url, "gist-stored-pull");
        let connection = own.connection();
        on_server(connection, STORED_TABLE);
        on_server(connection, STORED_OBJECTS);
        assert_eq!(scalar(connection, STORED_CLASSES), 7);
        let d = Demo::new("gist-stored-pull");
        succeeds(d.run(&["pull", "--db", connection]));
        let table = std::fs::read_to_string(d.dir.join("schema/app.shape.yml")).unwrap();
        for held in [
            "ix_doc",
            "ix_query",
            "ix_point",
            "ix_polygon",
            "ix_multi",
            "ix_net",
            "no_circle",
        ] {
            assert!(table.contains(held), "the pull holds `{held}`:\n{table}");
        }
        assert_eq!(table.matches("opclass:").count(), 1, "{table}");
        assert!(table.contains("opclass: inet_ops"), "{table}");
        d.commit();
        succeeds(d.run(&["baseline", "--db", connection, "--reason", "adopt"]));
        let next = succeeds(d.run(&["plan", "--db", connection]));
        assert!(stdout(&next).contains("No changes"), "{}", stdout(&next));
        succeeds(d.run(&["verify", "--db", connection]));

        // Declared by hand on the bare table, applied, and read back the same.
        let own = OwnDatabase::new(url, "gist-stored-declare");
        let connection = own.connection();
        on_server(connection, STORED_TABLE);
        let d = Demo::new("gist-stored-declare");
        succeeds(d.run(&["pull", "--db", connection]));
        d.commit();
        succeeds(d.run(&["baseline", "--db", connection, "--reason", "adopt"]));
        let path = d.dir.join("schema/app.shape.yml");
        let bare = std::fs::read_to_string(&path).unwrap();
        std::fs::write(&path, format!("{}\n{STORED_DECLARED}", bare.trim_end())).unwrap();
        d.commit();
        let plan = d.dir.join("plan.json");
        succeeds(d.run(&["plan", "--db", connection, "--out", plan.to_str().unwrap()]));
        succeeds(approved_apply(
            &d,
            connection,
            &plan,
            &["--allow", "constraint"],
        ));
        assert_eq!(scalar(connection, STORED_CLASSES), 7);
        let next = succeeds(d.run(&["plan", "--db", connection]));
        assert!(stdout(&next).contains("No changes"), "{}", stdout(&next));
        succeeds(d.run(&["verify", "--db", connection]));
    });
}

/// Only the engine's own default answers for itself. A class of a schema's own
/// that stores the same `box` as `point_ops` is no default, so reading it as one
/// would rebuild the index on a different class: it stays left out by name. A
/// package's default keeps its name on an expression key, whatever it stores.
#[test]
#[ignore = "needs PostgreSQL 18 and 16; set PBPS_TEST_PG_DB and PBPS_TEST_PG_OLD_DB"]
fn a_class_that_is_not_the_engines_default_is_not_read_as_omitted() {
    let _ = server();
    servers(|url| {
        let own = OwnDatabase::new(url, "gist-stored-other");
        let connection = own.connection();
        on_server(connection, STORED_TABLE);
        on_server(
            connection,
            "CREATE OPERATOR CLASS app.other_point_ops FOR TYPE point USING gist AS \
               OPERATOR 11 pg_catalog.|>> (point, point), \
               FUNCTION 1 pg_catalog.gist_point_consistent(internal, point, smallint, oid, internal), \
               FUNCTION 2 pg_catalog.gist_box_union(internal, internal), \
               FUNCTION 3 pg_catalog.gist_point_compress(internal), \
               FUNCTION 5 pg_catalog.gist_box_penalty(internal, internal, internal), \
               FUNCTION 6 pg_catalog.gist_box_picksplit(internal, internal), \
               FUNCTION 7 pg_catalog.gist_box_same(box, box, internal), \
               STORAGE box",
        );
        on_server(
            connection,
            "CREATE SCHEMA ext; CREATE EXTENSION btree_gist SCHEMA ext",
        );
        on_server(
            connection,
            "CREATE INDEX ix_other ON app.shape USING gist (point(x, y) app.other_point_ops); \
             CREATE INDEX ix_package ON app.shape USING gist ((a + 0))",
        );
        let d = Demo::new("gist-stored-other");
        let pulled = succeeds(d.run(&["pull", "--db", connection, "--extension", "btree_gist"]));
        let said = format!("{}{}", stdout(&pulled), stderr(&pulled));
        assert!(
            said.contains("`app.other_point_ops`") && said.contains("ix_other"),
            "{said}"
        );
        let table = std::fs::read_to_string(d.dir.join("schema/app.shape.yml")).unwrap();
        assert!(!table.contains("ix_other"), "{table}");
        assert!(table.contains("opclass: ext.gist_int4_ops"), "{table}");
    });
}
