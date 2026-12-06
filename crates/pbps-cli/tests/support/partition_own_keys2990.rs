//! A partitioned parent's `DROP COLUMN` takes a partition's own index or exclusion
//! constraint that holds the column with it, in no statement of the plan, or the
//! engine refuses it (#2990, DEC-2990.1). Planning refuses it by name instead, on
//! both pinned engines, before any statement, for a standing partition and for a
//! table attached ahead of the drop. The plans that drop the object, drop the
//! partition ahead of the column, or detach it with the column first, apply.
use super::{
    Demo, OwnDatabase, approved_apply, code, json_output, on_server, scalar, server, stderr,
    stdout, succeeds,
};

pub(super) fn said(output: &std::process::Output) -> String {
    format!("{}{}", stdout(output), stderr(output))
}

pub(super) const TREE: &str = "CREATE SCHEMA app; \
    CREATE TABLE app.ev (k integer NOT NULL, v integer NOT NULL, note text) \
      PARTITION BY RANGE (k); \
    CREATE TABLE app.ev_1 PARTITION OF app.ev FOR VALUES FROM (0) TO (10); \
    CREATE TABLE app.ev_rest PARTITION OF app.ev DEFAULT; \
    INSERT INTO app.ev VALUES (1, 1, 'a'), (2, 2, 'b'), (50, 1, 'c')";

pub(super) const V: &str = "  v:\n    type: integer\n    nullable: false\n";

pub(super) fn servers(mut check: impl FnMut(&str)) {
    for variable in ["PBPS_TEST_PG_OLD_DB", "PBPS_TEST_PG_DB"] {
        check(&std::env::var(variable).expect(variable));
    }
}

/// A project over the database as it stands, with its identities adopted.
pub(super) fn adopt(name: &str, connection: &str) -> Demo {
    let d = Demo::new(name);
    succeeds(d.run(&["pull", "--db", connection]));
    d.commit();
    succeeds(d.run(&["baseline", "--db", connection, "--reason", "adopt"]));
    d
}

pub(super) fn edit(d: &Demo, edit: impl FnOnce(&str) -> String) {
    let path = d.dir.join("schema/app.ev.yml");
    let held = std::fs::read_to_string(&path).unwrap();
    let edited = edit(&held);
    assert_ne!(edited, held, "{held}");
    std::fs::write(&path, edited).unwrap();
}

/// The declarations without the parent's column `v`, with the drop recorded.
pub(super) fn without_v(d: &Demo) {
    edit(d, |held| held.replacen(V, "", 1));
    succeeds(d.run(&["drop", "app.ev.v", "--reason", "not needed"]));
}

pub(super) fn entries(d: &Demo, connection: &str) -> usize {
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

/// A table the plan attaches holds the parent's columns as they stood, so the
/// attach runs ahead of the column drop and its own expression index or
/// exclusion would go with the column. Refused by name; the same attach applies
/// where the declarations give the object up, or it does not hold the column.
#[test]
#[ignore = "needs PostgreSQL 18 and 16; set PBPS_TEST_PG_DB and PBPS_TEST_PG_OLD_DB"]
fn a_table_attached_ahead_of_the_parents_column_drop_is_asked_for_its_own_keys() {
    let _ = server();
    servers(|url| {
        let table = "CREATE TABLE app.t (k integer NOT NULL, v integer NOT NULL, note text)";
        // The table's declaration moves under the parent, with `own` as its own.
        let attach = |d: &Demo, own: &str| {
            std::fs::remove_file(d.dir.join("schema/app.t.yml")).unwrap();
            edit(d, |held| {
                held.replacen(
                    "  ev_rest: default",
                    &format!("  t:\n    from: [\"20\"]\n    to: [\"30\"]\n{own}  ev_rest: default"),
                    1,
                )
            });
            without_v(d);
            d.commit();
        };
        let plans = |d: &Demo, connection: &str| {
            let plan = d.dir.join("plan.json");
            d.run(&["plan", "--db", connection, "--out", plan.to_str().unwrap()])
        };

        let own = OwnDatabase::new(url, "own-keys-attach");
        let connection = own.connection();
        on_server(
            connection,
            &format!(
                "{TREE}; {table}; CREATE INDEX t_own ON app.t ((v + 1)); \
                 ALTER TABLE app.t ADD CONSTRAINT t_excl \
                 EXCLUDE USING btree (k WITH =) WHERE (v > 0)"
            ),
        );
        let d = adopt("own-keys-attach", connection);
        let before = entries(&d, connection);
        attach(
            &d,
            "    indexes:\n      t_own:\n        keys:\n          - expression: (v + 1)\n\
             \x20   exclude:\n      t_excl:\n        method: btree\n        keys:\n          \
             - column: k\n            operator: \"=\"\n        where: (v > 0)\n",
        );
        let output = plans(&d, connection);
        let message = said(&output);
        assert_ne!(code(&output), 0, "{message}");
        for part in [
            "index `t_own` on `app.t`",
            "exclusion constraint `t_excl` on `app.t`",
            "column `v` of its parent app.ev is dropped",
        ] {
            assert!(message.contains(part), "{part}: {message}");
        }
        assert!(!d.dir.join("plan.json").exists());
        assert_eq!(
            scalar(
                connection,
                "SELECT count(*) FROM pg_inherits WHERE inhrelid = 'app.t'::regclass"
            ),
            0
        );
        assert_eq!(entries(&d, connection), before);

        // Negative: an own index that does not hold the column stays; one that
        // does, given up by the declarations, is dropped ahead of the attach.
        for (name, index, declared, held_after) in [
            (
                "own-keys-attach-k",
                "(k)",
                "    indexes:\n      t_own:\n        columns: [k]\n",
                1,
            ),
            ("own-keys-attach-gone", "((v + 1))", "", 0),
        ] {
            let own = OwnDatabase::new(url, name);
            let connection = own.connection();
            on_server(
                connection,
                &format!("{TREE}; {table}; CREATE INDEX t_own ON app.t {index}"),
            );
            let d = adopt(name, connection);
            attach(&d, declared);
            succeeds(plans(&d, connection));
            succeeds(approved_apply(
                &d,
                connection,
                &d.dir.join("plan.json"),
                &["--allow", "destructive,constraint"],
            ));
            succeeds(d.run(&["verify", "--db", connection]));
            assert_eq!(
                scalar(
                    connection,
                    "SELECT count(*) FROM pg_inherits WHERE inhrelid = 'app.t'::regclass"
                ),
                1
            );
            assert_eq!(
                scalar(
                    connection,
                    "SELECT count(*) FROM pg_index WHERE indrelid = 'app.t'::regclass"
                ),
                held_after
            );
        }
    });
}

/// A partition the plan drops, whose own exclusion holds the column in its
/// predicate or an expression key, would block the parent's column drop (2BP01),
/// so the partition goes first and the plan applies.
#[test]
#[ignore = "needs PostgreSQL 18 and 16; set PBPS_TEST_PG_DB and PBPS_TEST_PG_OLD_DB"]
fn a_dropped_partition_whose_exclusion_holds_the_column_goes_ahead_of_the_column_drop() {
    let _ = server();
    servers(|url| {
        let own = OwnDatabase::new(url, "own-keys-leaf-drop");
        let connection = own.connection();
        on_server(
            connection,
            &format!(
                "{TREE}; ALTER TABLE app.ev_1 \
                 ADD CONSTRAINT ev_1_pred EXCLUDE USING btree (k WITH =) WHERE (v > 0), \
                 ADD CONSTRAINT ev_1_expr EXCLUDE USING btree (((v + 1)) WITH =)"
            ),
        );
        let d = adopt("own-keys-leaf-drop", connection);
        edit(&d, |held| {
            let from = held.find("  ev_1:").unwrap();
            let to = held.find("  ev_rest:").unwrap();
            format!("{}{}", &held[..from], &held[to..]).replacen(V, "", 1)
        });
        succeeds(d.run(&[
            "intent",
            "--drop-table",
            "app.ev_1",
            "retired",
            "--drop",
            "app.ev.v",
            "not needed",
        ]));
        d.commit();
        let plan = d.dir.join("plan.json");
        succeeds(d.run(&["plan", "--db", connection, "--out", plan.to_str().unwrap()]));
        succeeds(approved_apply(
            &d,
            connection,
            &plan,
            &["--allow", "destructive"],
        ));
        succeeds(d.run(&["verify", "--db", connection]));
        assert_eq!(
            scalar(
                connection,
                "SELECT count(*) FROM pg_class WHERE relname = 'ev_1' AND relkind = 'r'"
            ),
            0
        );
    });
}
