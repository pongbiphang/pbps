//! A partitioned parent's `DROP COLUMN` takes a partition's own index or exclusion
//! constraint that holds the column with it, in no statement of the plan, or the
//! engine refuses it (#2990, DEC-2990.1). Planning refuses it by name instead, on
//! both pinned engines, before any statement. The plans that drop the object, or
//! detach the partition with the column first, apply.
use super::{
    Demo, OwnDatabase, approved_apply, code, json_output, on_server, scalar, server, stderr,
    stdout, succeeds,
};

fn said(output: &std::process::Output) -> String {
    format!("{}{}", stdout(output), stderr(output))
}

const TREE: &str = "CREATE SCHEMA app; \
    CREATE TABLE app.ev (k integer NOT NULL, v integer NOT NULL, note text) \
      PARTITION BY RANGE (k); \
    CREATE TABLE app.ev_1 PARTITION OF app.ev FOR VALUES FROM (0) TO (10); \
    CREATE TABLE app.ev_rest PARTITION OF app.ev DEFAULT; \
    INSERT INTO app.ev VALUES (1, 1, 'a'), (2, 2, 'b'), (50, 1, 'c')";

const V: &str = "  v:\n    type: integer\n    nullable: false\n";

fn servers(mut check: impl FnMut(&str)) {
    for variable in ["PBPS_TEST_PG_OLD_DB", "PBPS_TEST_PG_DB"] {
        check(&std::env::var(variable).expect(variable));
    }
}

/// A project over the database as it stands, with its identities adopted.
fn adopt(name: &str, connection: &str) -> Demo {
    let d = Demo::new(name);
    succeeds(d.run(&["pull", "--db", connection]));
    d.commit();
    succeeds(d.run(&["baseline", "--db", connection, "--reason", "adopt"]));
    d
}

fn edit(d: &Demo, edit: impl FnOnce(&str) -> String) {
    let path = d.dir.join("schema/app.ev.yml");
    let held = std::fs::read_to_string(&path).unwrap();
    let edited = edit(&held);
    assert_ne!(edited, held, "{held}");
    std::fs::write(&path, edited).unwrap();
}

/// The declarations without the parent's column `v`, with the drop recorded.
fn without_v(d: &Demo) {
    edit(d, |held| held.replacen(V, "", 1));
    succeeds(d.run(&["drop", "app.ev.v", "--reason", "not needed"]));
}

fn entries(d: &Demo, connection: &str) -> usize {
    let listed = json_output(succeeds(
        d.run(&["state", "list", "--db", connection, "--format", "json"]),
    ));
    listed["data"]["entries"].as_array().unwrap().len()
}

/// The column, the partition's own index and its own constraint, as they stand.
fn standing(connection: &str) -> (i64, i64, i64) {
    (
        scalar(
            connection,
            "SELECT count(*) FROM pg_attribute WHERE attrelid = 'app.ev'::regclass \
             AND attname = 'v' AND NOT attisdropped",
        ),
        scalar(
            connection,
            "SELECT count(*) FROM pg_class WHERE relname = 'ev_1_own' AND relkind = 'i'",
        ),
        scalar(
            connection,
            "SELECT count(*) FROM pg_constraint WHERE conname = 'ev_1_excl' AND contype = 'x'",
        ),
    )
}

/// The refusal names the partition, each own object and the column.
fn refuses_both(output: &std::process::Output) {
    let said = said(output);
    assert_ne!(code(output), 0, "{said}");
    for part in [
        "index `ev_1_own` on `app.ev_1`",
        "exclusion constraint `ev_1_excl` on `app.ev_1`",
        "column `v` of its parent app.ev is dropped",
        "or keep the column",
    ] {
        assert!(said.contains(part), "{part}: {said}");
    }
}

/// An expression index and a predicate exclusion stay declared once the column is
/// gone, since their text is not parsed, so the declarations are valid. Planning
/// refuses them, transactional and staged alike, and nothing changes.
#[test]
#[ignore = "needs PostgreSQL 18 and 16; set PBPS_TEST_PG_DB and PBPS_TEST_PG_OLD_DB"]
fn a_parents_column_drop_under_a_partitions_own_expression_is_refused_before_any_statement() {
    let _ = server();
    servers(|url| {
        let own = OwnDatabase::new(url, "own-keys-expr");
        let connection = own.connection();
        on_server(
            connection,
            &format!(
                "{TREE}; CREATE INDEX ev_1_own ON app.ev_1 ((v + 1)); \
                 ALTER TABLE app.ev_1 ADD CONSTRAINT ev_1_excl \
                 EXCLUDE USING btree (k WITH =) WHERE (v > 0)"
            ),
        );
        let d = adopt("own-keys-expr", connection);
        let before = entries(&d, connection);
        without_v(&d);
        // Against the revision that held the column, then against the database.
        refuses_both(&d.run(&["plan"]));
        d.commit();
        let plan = d.dir.join("plan.json");
        for staged in [&[][..], &["--staged"][..]] {
            let mut args = vec!["plan", "--db", connection, "--out", plan.to_str().unwrap()];
            args.extend_from_slice(staged);
            refuses_both(&d.run(&args));
            assert!(!plan.exists(), "a refused plan is not written");
        }
        assert_eq!(standing(connection), (1, 1, 1));
        assert_eq!(entries(&d, connection), before);
    });
}

/// A column dropped and added again under its name keeps plain keys declared, and
/// the engine would take both with the old column.
#[test]
#[ignore = "needs PostgreSQL 18 and 16; set PBPS_TEST_PG_DB and PBPS_TEST_PG_OLD_DB"]
fn a_parents_column_replaced_under_its_name_is_refused_while_a_partitions_own_keys_hold_it() {
    let _ = server();
    servers(|url| {
        let own = OwnDatabase::new(url, "own-keys-readd");
        let connection = own.connection();
        on_server(
            connection,
            &format!(
                "{TREE}; CREATE INDEX ev_1_own ON app.ev_1 (v); \
                 ALTER TABLE app.ev_1 ADD CONSTRAINT ev_1_excl EXCLUDE USING btree (v WITH =)"
            ),
        );
        let d = adopt("own-keys-readd", connection);
        let before = entries(&d, connection);
        without_v(&d);
        edit(&d, |held| {
            held.replacen(
                "    type: text\n",
                "    type: text\n  v:\n    type: bigint\n",
                1,
            )
        });
        refuses_both(&d.run(&["plan"]));
        assert_eq!(standing(connection), (1, 1, 1));
        assert_eq!(entries(&d, connection), before);
    });
}

/// The accepted plans: a column no own object holds; the column with both own
/// objects dropped in the same plan; and the column dropped from the parent while
/// the partition holding the index on it is detached and keeps it.
#[test]
#[ignore = "needs PostgreSQL 18 and 16; set PBPS_TEST_PG_DB and PBPS_TEST_PG_OLD_DB"]
fn a_parents_column_drop_applies_where_no_own_object_is_lost() {
    let _ = server();
    servers(|url| {
        let setup = format!(
            "{TREE}; CREATE INDEX ev_1_own ON app.ev_1 ((v + 1)); \
             ALTER TABLE app.ev_1 ADD CONSTRAINT ev_1_excl EXCLUDE USING btree (v WITH =)"
        );
        let applied = |d: &Demo, connection: &str| {
            // A table the declarations add gets its identities from a local plan.
            succeeds(d.run(&["plan"]));
            d.commit();
            let plan = d.dir.join("plan.json");
            succeeds(d.run(&["plan", "--db", connection, "--out", plan.to_str().unwrap()]));
            succeeds(approved_apply(
                d,
                connection,
                &plan,
                &["--allow", "destructive"],
            ));
            let next = succeeds(d.run(&["plan", "--db", connection]));
            assert!(stdout(&next).contains("No changes"), "{}", stdout(&next));
            succeeds(d.run(&["verify", "--db", connection]));
        };

        let own = OwnDatabase::new(url, "own-keys-other");
        let connection = own.connection();
        on_server(connection, &setup);
        let d = adopt("own-keys-other", connection);
        edit(&d, |held| held.replacen("  note:\n    type: text\n", "", 1));
        succeeds(d.run(&["drop", "app.ev.note", "--reason", "not needed"]));
        applied(&d, connection);
        assert_eq!(standing(connection), (1, 1, 1));

        let own = OwnDatabase::new(url, "own-keys-dropped");
        let connection = own.connection();
        on_server(connection, &setup);
        let d = adopt("own-keys-dropped", connection);
        without_v(&d);
        edit(&d, |held| {
            let from = held.find("  ev_1:").unwrap();
            let to = held.find("  ev_rest:").unwrap();
            format!(
                "{}  ev_1:\n    from: [\"0\"]\n    to: [\"10\"]\n{}",
                &held[..from],
                &held[to..]
            )
        });
        succeeds(d.run(&[
            "drop-exclusion",
            "app.ev_1",
            "ev_1_excl",
            "--reason",
            "the column goes",
        ]));
        applied(&d, connection);
        assert_eq!(standing(connection), (0, 0, 0));

        let own = OwnDatabase::new(url, "own-keys-detach");
        let connection = own.connection();
        on_server(
            connection,
            &format!("{TREE}; CREATE INDEX ev_1_own ON app.ev_1 ((v + 1))"),
        );
        let d = adopt("own-keys-detach", connection);
        without_v(&d);
        edit(&d, |held| {
            let from = held.find("  ev_1:").unwrap();
            let to = held.find("  ev_rest:").unwrap();
            format!("{}{}", &held[..from], &held[to..])
        });
        std::fs::write(
            d.dir.join("schema/app.ev_1.yml"),
            format!(
                "table: app.ev_1\ncolumns:\n  k:\n    type: integer\n    nullable: false\n\
                 {V}  note:\n    type: text\nindexes:\n  ev_1_own:\n    keys:\n      \
                 - expression: (v + 1)\n"
            ),
        )
        .unwrap();
        applied(&d, connection);
        assert_eq!(standing(connection), (0, 1, 0));
        assert_eq!(
            scalar(
                connection,
                "SELECT count(*) FROM pg_index WHERE indrelid = 'app.ev_1'::regclass"
            ),
            1
        );
    });
}
