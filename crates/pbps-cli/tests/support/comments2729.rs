//! Table and column comments through the tool (#2729 PR A, DEC-2729.1): a pulled project
//! starts in sync and rebuilds an equal database; one statement per edit; a comment nothing
//! declares is left alone and counted; `description: ""` removes one; the bytes of a comment
//! survive pull, file and apply; a rename keeps a comment and a rename beside an edit plans one
//! statement under the final name; a partition's comment is its own; the closing guard refuses
//! another session's edit of a comment the plan wrote. Each case runs on both pinned engines.
use super::{
    Demo, OwnDatabase, approved_apply, code, connected_artifact, on_server, scalar, server, stderr,
    stdout, succeeds,
};

fn servers(mut check: impl FnMut(&str)) {
    for variable in ["PBPS_TEST_PG_OLD_DB", "PBPS_TEST_PG_DB"] {
        check(&std::env::var(variable).expect(variable));
    }
}

fn said(output: &std::process::Output) -> String {
    format!("{}{}", stdout(output), stderr(output))
}

/// A table and three columns with comments, a table with none, one that sits beside an
/// undeclared column, and a partitioned parent whose partitions differ.
const SETUP: &str = "CREATE SCHEMA app; \
    CREATE TABLE app.docs (id integer PRIMARY KEY, body text, note text, tag text); \
    COMMENT ON TABLE app.docs IS 'docs table'; \
    COMMENT ON COLUMN app.docs.body IS 'the body'; \
    COMMENT ON COLUMN app.docs.note IS 'the note'; \
    CREATE TABLE app.plain (id integer PRIMARY KEY, label text); \
    CREATE TABLE app.ev (id integer, at integer, PRIMARY KEY (id, at)) PARTITION BY RANGE (at); \
    COMMENT ON TABLE app.ev IS 'parent events'; \
    CREATE TABLE app.ev_1 PARTITION OF app.ev FOR VALUES FROM (0) TO (10); \
    COMMENT ON TABLE app.ev_1 IS 'first partition'; \
    CREATE TABLE app.ev_2 PARTITION OF app.ev FOR VALUES FROM (10) TO (20)";

fn schema_file(d: &Demo, name: &str) -> std::path::PathBuf {
    d.dir.join("schema").join(name)
}

fn read(d: &Demo, name: &str) -> String {
    std::fs::read_to_string(schema_file(d, name)).unwrap()
}

/// How many comments the catalog holds on `object` (a regclass), at any column.
fn comments_on(connection: &str, object: &str) -> i64 {
    scalar(
        connection,
        &format!("SELECT count(*) FROM pg_description WHERE objoid = '{object}'::regclass"),
    )
}

/// Whether `object` (at `subid`, 0 the table) carries exactly `text`.
fn has_comment(connection: &str, object: &str, subid: i32, text: &str) -> bool {
    scalar(
        connection,
        &format!(
            "SELECT count(*) FROM pg_description WHERE objoid = '{object}'::regclass \
             AND objsubid = {subid} AND description = '{text}'"
        ),
    ) == 1
}

/// Pulled, the project is committed, adopted and verifies.
fn adopted(connection: &str, name: &str) -> Demo {
    let d = Demo::new(name);
    succeeds(d.run(&["pull", "--db", connection]));
    d.commit();
    succeeds(d.run(&["baseline", "--db", connection, "--reason", "adopt"]));
    succeeds(d.run(&["validate"]));
    d
}

/// The plan file of a committed project against `connection`; the offline plan and the commit
/// `connected_artifact` makes would find nothing to commit after [`adopted`].
fn artifact(d: &Demo, connection: &str) -> std::path::PathBuf {
    let path = d.dir.join("rebuild-plan.json");
    succeed_plan(d, connection, &path);
    path
}

fn succeed_plan(d: &Demo, connection: &str, path: &std::path::Path) {
    succeeds(d.run(&["plan", "--db", connection, "--out", path.to_str().unwrap()]));
}

/// `plan --db` to a plan file and its SQL; the SQL text.
fn plan_sql(d: &Demo, connection: &str) -> (std::path::PathBuf, String) {
    let plan = d.dir.join("plan.json");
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
    (plan, std::fs::read_to_string(&sql).unwrap())
}

fn no_changes(d: &Demo, connection: &str) -> String {
    let out = succeeds(d.run(&["plan", "--db", connection]));
    assert!(stdout(&out).contains("No changes"), "{}", said(&out));
    stdout(&out)
}

/// Pulled, a database with comments is a project that plans nothing, and the partitions keep
/// their own; the project rebuilds an empty database to the same comments, and pulled again
/// from there it is the same files (the round trip). Negatives: a table with no comments has no
/// `description`, and a partition without one does not take its parent's.
#[test]
#[ignore = "needs PostgreSQL 18 and 16; set PBPS_TEST_PG_DB and PBPS_TEST_PG_OLD_DB"]
fn a_pulled_project_is_in_sync_and_rebuilds_the_same_comments() {
    let _ = server();
    servers(|url| {
        let own = OwnDatabase::new(url, "comments-round-trip");
        let connection = own.connection();
        on_server(connection, SETUP);
        let d = adopted(connection, "comments-round-trip");
        let docs = read(&d, "app.docs.yml");
        for held in [
            "description: docs table",
            "description: the body",
            "description: the note",
        ] {
            assert!(docs.contains(held), "the pull writes `{held}`:\n{docs}");
        }
        assert!(!read(&d, "app.plain.yml").contains("description"));
        let ev = read(&d, "app.ev.yml");
        assert!(
            ev.contains("parent events") && ev.contains("first partition"),
            "{ev}"
        );
        assert_eq!(ev.matches("description:").count(), 2, "ev_2 has none: {ev}");
        let plan = no_changes(&d, connection);
        assert!(!plan.contains("not declared"), "{plan}");
        succeeds(d.run(&["verify", "--db", connection]));

        let target = OwnDatabase::new(url, "comments-rebuilt");
        let db = target.connection();
        on_server(db, "CREATE SCHEMA app");
        succeeds(d.run(&["baseline", "--db", db, "--reason", "empty database"]));
        let plan_file = artifact(&d, db);
        succeeds(approved_apply(&d, db, &plan_file, &[]));
        assert!(has_comment(db, "app.docs", 0, "docs table"));
        assert!(has_comment(db, "app.docs", 2, "the body"));
        assert!(has_comment(db, "app.ev", 0, "parent events"));
        assert!(has_comment(db, "app.ev_1", 0, "first partition"));
        assert_eq!(
            comments_on(db, "app.ev_2"),
            0,
            "a partition's comment is its own"
        );
        assert_eq!(comments_on(db, "app.plain"), 0);
        no_changes(&d, db);

        let again = Demo::new("comments-round-trip-again");
        succeeds(again.run(&["pull", "--db", db]));
        for file in ["app.docs.yml", "app.plain.yml", "app.ev.yml"] {
            assert_eq!(read(&again, file), read(&d, file), "{file}");
        }
    });
}

/// One statement per edit; an undeclared comment is left alone, counted once, and not drift;
/// declared, with other text, it is planned; `""` removes a comment and plans nothing where there
/// is none; a rename keeps the comment and plans no statement, and a rename beside an edit plans
/// one under the new name, after the rename.
#[test]
#[ignore = "needs PostgreSQL 18 and 16; set PBPS_TEST_PG_DB and PBPS_TEST_PG_OLD_DB"]
fn each_edit_is_one_statement_and_an_undeclared_comment_is_left_alone() {
    let _ = server();
    servers(|url| {
        let own = OwnDatabase::new(url, "comments-edits");
        let connection = own.connection();
        on_server(connection, SETUP);
        let d = adopted(connection, "comments-edits");
        let docs = schema_file(&d, "app.docs.yml");

        // One edit, one statement; applied, the next plan is empty.
        std::fs::write(
            &docs,
            read(&d, "app.docs.yml").replace("the body", "edited body"),
        )
        .unwrap();
        d.commit();
        let (plan, sql) = plan_sql(&d, connection);
        assert_eq!(sql.matches("COMMENT ON").count(), 1, "{sql}");
        assert!(
            sql.contains("COMMENT ON COLUMN \"app\".\"docs\".\"body\" IS E'edited body';"),
            "{sql}"
        );
        succeeds(approved_apply(&d, connection, &plan, &[]));
        assert!(has_comment(connection, "app.docs", 2, "edited body"));
        no_changes(&d, connection);

        // A comment nobody declared: no change, one line, no drift. Declared with other text, it
        // is planned.
        on_server(
            connection,
            "COMMENT ON COLUMN app.plain.label IS 'ops note'",
        );
        let said_plan = no_changes(&d, connection);
        assert!(
            said_plan.contains(
                "1 comment in the database is not declared; pbps leaves them as they are."
            ),
            "{said_plan}"
        );
        succeeds(d.run(&["verify", "--db", connection]));
        let plain = schema_file(&d, "app.plain.yml");
        let text = read(&d, "app.plain.yml");
        std::fs::write(
            &plain,
            text.replacen("  label:\n", "  label:\n    description: declared\n", 1),
        )
        .unwrap();
        d.commit();
        let (plan, sql) = plan_sql(&d, connection);
        assert_eq!(sql.matches("COMMENT ON").count(), 1, "{sql}");
        succeeds(approved_apply(&d, connection, &plan, &[]));
        assert!(has_comment(connection, "app.plain", 2, "declared"));

        // A pure rename keeps the comment and plans none; renamed and edited, it plans one,
        // after the rename.
        std::fs::write(
            &docs,
            read(&d, "app.docs.yml").replace("  note:\n", "  remark:\n"),
        )
        .unwrap();
        succeeds(d.run(&["rename", "app.docs.note", "remark"]));
        d.commit();
        let (plan, sql) = plan_sql(&d, connection);
        assert!(
            sql.contains("RENAME COLUMN") && !sql.contains("COMMENT ON"),
            "{sql}"
        );
        succeeds(approved_apply(
            &d,
            connection,
            &plan,
            &["--allow", "rename"],
        ));
        assert!(
            has_comment(connection, "app.docs", 3, "the note"),
            "the comment followed the column"
        );
        std::fs::write(
            &docs,
            read(&d, "app.docs.yml")
                .replace("  body:\n", "  memo:\n")
                .replace("edited body", "memo text"),
        )
        .unwrap();
        succeeds(d.run(&["rename", "app.docs.body", "memo"]));
        d.commit();
        let (plan, sql) = plan_sql(&d, connection);
        assert_eq!(sql.matches("COMMENT ON").count(), 1, "{sql}");
        assert!(
            sql.find("RENAME COLUMN").unwrap() < sql.find("COMMENT ON").unwrap()
                && sql.contains("\"memo\" IS E'memo text'"),
            "{sql}"
        );
        succeeds(approved_apply(
            &d,
            connection,
            &plan,
            &["--allow", "rename"],
        ));
        assert!(has_comment(connection, "app.docs", 2, "memo text"));
        no_changes(&d, connection);

        // `""` removes; where there is no comment it plans nothing.
        std::fs::write(
            &docs,
            read(&d, "app.docs.yml")
                .replace("description: the note", "description: \"\"")
                .replacen("  tag:\n", "  tag:\n    description: \"\"\n", 1),
        )
        .unwrap();
        d.commit();
        let (plan, sql) = plan_sql(&d, connection);
        assert_eq!(sql.matches("COMMENT ON").count(), 1, "{sql}");
        assert!(sql.contains("IS NULL;"), "{sql}");
        succeeds(approved_apply(&d, connection, &plan, &[]));
        assert!(!has_comment(connection, "app.docs", 3, "the note"));
        assert_eq!(
            scalar(
                connection,
                "SELECT count(*) FROM pg_description WHERE objoid = 'app.docs'::regclass AND objsubid = 4"
            ),
            0
        );
        no_changes(&d, connection);
    });
}

/// The bytes of a comment survive the pull, the file and the apply: quotes, a backslash, CRLF,
/// tabs, edge spaces, Unicode, YAML-looking lines, a trailing newline and 100 KB. A database
/// rebuilt from the pulled files holds the same bytes (compared by length and hash).
#[test]
#[ignore = "needs PostgreSQL 18 and 16; set PBPS_TEST_PG_DB and PBPS_TEST_PG_OLD_DB"]
fn a_comments_bytes_survive_the_pull_the_file_and_the_apply() {
    let _ = server();
    // The expressions that build each text, as the server evaluates them.
    let texts: [(&str, &str); 8] = [
        ("t1", r#"E'it''s a "quote" and a \\ back\\slash'"#),
        ("t2", r"E'line one\r\nline two\r\n'"),
        ("t3", r"E'tab\there\t'"),
        ("t4", "E'  leading and trailing  '"),
        ("t5", r"E'中文 \U0001F600 e\u0301'"),
        (
            "t6",
            r"E'yes\nnull\n- a list item\nkey: value\n# not a comment\n---\n'",
        ),
        ("t7", r"repeat(E'line of text that is long enough\n', 3200)"),
        ("t8", r"E'trailing newline\n'"),
    ];
    let fingerprint = |connection: &str, table: &str, subid: i32| -> (i64, i64) {
        let of = |expression: &str| {
            scalar(
                connection,
                &format!(
                    "SELECT {expression} FROM pg_description WHERE objoid = 'app.{table}'::regclass \
                     AND objsubid = {subid}"
                ),
            )
        };
        (
            of("length(description)::bigint"),
            of("('x' || substr(md5(description), 1, 15))::bit(60)::bigint"),
        )
    };
    servers(|url| {
        let own = OwnDatabase::new(url, "comments-bytes");
        let connection = own.connection();
        on_server(connection, "CREATE SCHEMA app");
        for (table, expression) in texts {
            on_server(
                connection,
                &format!(
                    "CREATE TABLE app.{table} (id integer PRIMARY KEY, v text); \
                     DO $do$ BEGIN \
                       EXECUTE format('COMMENT ON TABLE app.{table} IS %L', {expression}); \
                       EXECUTE format('COMMENT ON COLUMN app.{table}.v IS %L', {expression}); \
                     END $do$"
                ),
            );
        }
        let d = adopted(connection, "comments-bytes");
        let target = OwnDatabase::new(url, "comments-bytes-rebuilt");
        let db = target.connection();
        on_server(db, "CREATE SCHEMA app");
        succeeds(d.run(&["baseline", "--db", db, "--reason", "empty database"]));
        let plan_file = artifact(&d, db);
        succeeds(approved_apply(&d, db, &plan_file, &[]));
        for (table, _) in texts {
            for subid in [0, 2] {
                assert_eq!(
                    fingerprint(db, table, subid),
                    fingerprint(connection, table, subid),
                    "{table} at {subid}"
                );
            }
        }
        assert!(fingerprint(db, "t7", 0).0 >= 100_000);
        no_changes(&d, db);
    });
}

/// A new table and a new column get their declared comments after they are created; the plan
/// is the create plus one statement per comment. Negative: a column the plan adds without a
/// `description` gets none.
#[test]
#[ignore = "needs PostgreSQL 18 and 16; set PBPS_TEST_PG_DB and PBPS_TEST_PG_OLD_DB"]
fn a_created_table_and_an_added_column_get_their_comments() {
    let _ = server();
    servers(|url| {
        let own = OwnDatabase::new(url, "comments-created");
        let connection = own.connection();
        on_server(connection, SETUP);
        let d = adopted(connection, "comments-created");
        std::fs::write(
            schema_file(&d, "app.fresh.yml"),
            "table: app.fresh\ndescription: fresh table\ncolumns:\n  id:\n    type: integer\n    \
             nullable: false\n    description: fresh id\n  v:\n    type: text\nprimary_key: [id]\n",
        )
        .unwrap();
        let docs = read(&d, "app.docs.yml");
        std::fs::write(
            schema_file(&d, "app.docs.yml"),
            docs.replacen(
                "columns:\n",
                "columns:\n  added:\n    type: text\n    description: added later\n  bare:\n    type: text\n",
                1,
            ),
        )
        .unwrap();
        let path = connected_artifact(&d, connection, false);
        succeeds(approved_apply(&d, connection, &path, &[]));
        assert!(has_comment(connection, "app.fresh", 0, "fresh table"));
        assert!(has_comment(connection, "app.fresh", 1, "fresh id"));
        assert_eq!(comments_on(connection, "app.fresh"), 2);
        assert_eq!(
            scalar(
                connection,
                "SELECT count(*) FROM pg_description d JOIN pg_attribute a \
                 ON a.attrelid = d.objoid AND a.attnum = d.objsubid \
                 WHERE d.objoid = 'app.docs'::regclass AND a.attname = 'added' \
                 AND d.description = 'added later'"
            ),
            1
        );
        assert_eq!(
            scalar(
                connection,
                "SELECT count(*) FROM pg_description d JOIN pg_attribute a \
                 ON a.attrelid = d.objoid AND a.attnum = d.objsubid \
                 WHERE d.objoid = 'app.docs'::regclass AND a.attname = 'bare'"
            ),
            0
        );
        no_changes(&d, connection);
    });
}

/// A comment the plan sets is held to the apply's close: another writer edits it after the plan
/// wrote it, and the apply says so (the event trigger stands in for the other session, once).
#[test]
#[ignore = "needs PostgreSQL 18 and 16; set PBPS_TEST_PG_DB and PBPS_TEST_PG_OLD_DB"]
fn another_sessions_edit_of_a_comment_the_plan_wrote_is_refused() {
    let _ = server();
    servers(|url| {
        let own = OwnDatabase::new(url, "comments-guard");
        let connection = own.connection();
        on_server(connection, SETUP);
        let d = adopted(connection, "comments-guard");
        let docs = schema_file(&d, "app.docs.yml");
        std::fs::write(
            &docs,
            read(&d, "app.docs.yml").replace("docs table", "planned text"),
        )
        .unwrap();
        d.commit();
        // The apply's statements run in a transaction the plan owns; a trigger stands in for the
        // other session by editing the comment as the first statement of the apply runs.
        let (plan, _) = plan_sql(&d, connection);
        on_server(
            connection,
            "CREATE FUNCTION public.pbps_concurrent_comment() RETURNS event_trigger LANGUAGE plpgsql AS \
             $$ BEGIN IF coalesce(current_setting('pbps.once', true), '') = '' THEN \
               PERFORM set_config('pbps.once', '1', true); \
               EXECUTE 'COMMENT ON TABLE app.docs IS ''someone else'''; END IF; END $$; \
             CREATE EVENT TRIGGER pbps_concurrent_comment ON ddl_command_end \
             WHEN TAG IN ('COMMENT') EXECUTE FUNCTION public.pbps_concurrent_comment()",
        );
        let refused = approved_apply(&d, connection, &plan, &[]);
        on_server(
            connection,
            "DROP EVENT TRIGGER pbps_concurrent_comment; DROP FUNCTION public.pbps_concurrent_comment()",
        );
        assert_ne!(code(&refused), 0, "{}", said(&refused));
        assert!(said(&refused).contains("comment"), "{}", said(&refused));
    });
}

/// An approved `rebuild-table` replaces a partitioned table and its partitions, and the
/// replacements carry the declared comments: the parent's, the partition's own and a column's
/// (#2729). Before, the expansion built the tables with no `COMMENT ON` while the recorded state
/// held the descriptions. Negative: a comment nothing declares is not invented, and the next plan
/// is empty.
#[test]
#[ignore = "needs PostgreSQL 18 and 16; set PBPS_TEST_PG_DB and PBPS_TEST_PG_OLD_DB"]
fn an_approved_rebuild_keeps_the_declared_comments_of_the_table_its_partitions_and_its_columns() {
    let _ = server();
    servers(|url| {
        let own = OwnDatabase::new(url, "comments-rebuild");
        let connection = own.connection();
        on_server(
            connection,
            "CREATE SCHEMA app; \
             CREATE TABLE app.p (k integer NOT NULL, bucket integer NOT NULL, label text, note text) \
               PARTITION BY RANGE (k); \
             CREATE TABLE app.p1 PARTITION OF app.p FOR VALUES FROM (0) TO (10); \
             CREATE TABLE app.p2 PARTITION OF app.p FOR VALUES FROM (10) TO (20); \
             INSERT INTO app.p VALUES (1, 2, 'a', 'x'), (11, 4, 'b', 'y'); \
             COMMENT ON TABLE app.p IS 'the parent'; \
             COMMENT ON COLUMN app.p.label IS 'the label'; \
             COMMENT ON TABLE app.p1 IS 'first partition'; \
             COMMENT ON COLUMN app.p.note IS 'ops note'",
        );
        let d = adopted(connection, "comments-rebuild");
        let file = schema_file(&d, "app.p.yml");
        let text = read(&d, "app.p.yml");
        assert!(
            text.contains("the parent") && text.contains("first partition"),
            "{text}"
        );
        // `note`'s comment is dropped from the declarations: unmanaged, so the rebuild owes it
        // nothing, and the plan must not invent one.
        let text = text.replace("    description: ops note\n", "");
        std::fs::write(
            &file,
            text.replace("  k:\n    type: integer", "  k:\n    type: bigint"),
        )
        .unwrap();
        succeeds(d.run(&[
            "rebuild-table",
            "app.p",
            "--max-rows",
            "10",
            "--reason",
            "maintenance",
        ]));
        d.commit();
        let (plan, sql) = plan_sql(&d, connection);
        assert!(
            sql.contains("COMMENT ON"),
            "the rebuild writes comments:\n{sql}"
        );
        succeeds(approved_apply(
            &d,
            connection,
            &plan,
            &["--allow", "destructive,rename,constraint,narrowing,revoke"],
        ));
        assert!(has_comment(connection, "app.p", 0, "the parent"));
        assert!(has_comment(connection, "app.p1", 0, "first partition"));
        assert_eq!(scalar(connection, "SELECT count(*) FROM app.p"), 2);
        assert_eq!(comments_on(connection, "app.p2"), 0);
        // The parent's table comment and `label`'s survive; `note` was never declared and is
        // not in the replacement.
        assert_eq!(
            comments_on(connection, "app.p"),
            2,
            "the parent and `label` only"
        );
        no_changes(&d, connection);
    });
}

/// An index whose name needs quoting, as SQL and as a `regclass` text inside a literal.
const ODD_SQL: &str = r#"app."Odd ""name"" 'ix'""#;
const ODD: &str = r#"app."Odd ""name"" ''ix''""#;

/// Indexes with comments: a table's, one with a name and a text that need quoting, one with
/// none; a partitioned parent's, a partition's own and a clone; and the index behind a key,
/// whose comment is not an index's.
fn index_setup(connection: &str) {
    on_server(
        connection,
        &format!(
            "CREATE SCHEMA app; \
             CREATE TABLE app.docs (id integer PRIMARY KEY, body text, tag text); \
             CREATE INDEX docs_body ON app.docs (body); \
             CREATE INDEX docs_bare ON app.docs (tag); \
             CREATE INDEX \"Odd \"\"name\"\" 'ix'\" ON app.docs (id, tag); \
             COMMENT ON INDEX app.docs_body IS 'by body'; \
             COMMENT ON INDEX {ODD_SQL} IS E'it''s \"odd\" \\\\ here'; \
             COMMENT ON INDEX app.docs_pkey IS 'behind the key'; \
             CREATE TABLE app.ev (id integer, at integer) PARTITION BY RANGE (at); \
             CREATE TABLE app.ev_1 PARTITION OF app.ev FOR VALUES FROM (0) TO (10); \
             CREATE INDEX ev_id ON app.ev (id); \
             CREATE INDEX ev_1_own ON app.ev_1 (at); \
             COMMENT ON INDEX app.ev_id IS 'parent index'; \
             COMMENT ON INDEX app.ev_1_own IS 'own index'; \
             COMMENT ON INDEX app.ev_1_id_idx IS 'a clone'"
        ),
    );
}

const ODD_TEXT: &str = r#"it''s "odd" \ here"#;

/// Pulled, a database with index comments plans nothing and rebuilds the same comments: a
/// table's, a partitioned parent's and a partition's own. Negatives: a clone's and the one on
/// the index behind a key are not written, only named by the pull, and an index with no
/// comment has no `description`.
#[test]
#[ignore = "needs PostgreSQL 18 and 16; set PBPS_TEST_PG_DB and PBPS_TEST_PG_OLD_DB"]
fn a_pulled_projects_index_comments_are_in_sync_and_rebuild_the_same() {
    let _ = server();
    servers(|url| {
        let own = OwnDatabase::new(url, "comments-index-trip");
        let connection = own.connection();
        index_setup(connection);
        let d = Demo::new("comments-index-trip");
        let pulled = said(&succeeds(d.run(&["pull", "--db", connection])));
        for unheld in ["app.docs_pkey", "app.ev_1_id_idx"] {
            assert!(pulled.contains(unheld), "{unheld} is named:\n{pulled}");
        }
        for held in ["app.docs_body", "app.ev_id", "app.ev_1_own"] {
            assert!(!pulled.contains(held), "{held} is held:\n{pulled}");
        }
        d.commit();
        succeeds(d.run(&["baseline", "--db", connection, "--reason", "adopt"]));
        let docs = read(&d, "app.docs.yml");
        assert_eq!(
            docs.matches("description:").count(),
            2,
            "two indexes:\n{docs}"
        );
        assert!(docs.contains("description: by body"), "{docs}");
        let ev = read(&d, "app.ev.yml");
        assert_eq!(ev.matches("description:").count(), 2, "{ev}");
        assert!(
            ev.contains("parent index") && ev.contains("own index"),
            "{ev}"
        );
        let plan = no_changes(&d, connection);
        assert!(!plan.contains("not declared"), "{plan}");
        succeeds(d.run(&["verify", "--db", connection]));

        let target = OwnDatabase::new(url, "comments-index-rebuilt");
        let db = target.connection();
        on_server(db, "CREATE SCHEMA app");
        succeeds(d.run(&["baseline", "--db", db, "--reason", "empty database"]));
        let plan_file = artifact(&d, db);
        succeeds(approved_apply(&d, db, &plan_file, &[]));
        assert!(has_comment(db, "app.docs_body", 0, "by body"));
        assert!(has_comment(db, ODD, 0, ODD_TEXT));
        assert!(has_comment(db, "app.ev_id", 0, "parent index"));
        assert!(has_comment(db, "app.ev_1_own", 0, "own index"));
        for none in ["app.docs_bare", "app.docs_pkey", "app.ev_1_id_idx"] {
            assert_eq!(comments_on(db, none), 0, "{none}");
        }
        no_changes(&d, db);
        let again = Demo::new("comments-index-trip-again");
        succeeds(again.run(&["pull", "--db", db]));
        for file in ["app.docs.yml", "app.ev.yml"] {
            assert_eq!(read(&again, file), read(&d, file), "{file}");
        }
    });
}

/// An index's comment is set, changed and cleared by one statement each; one nothing declares
/// survives an apply and is counted; an index whose definition changes gets its declared
/// comment back after it is built again.
#[test]
#[ignore = "needs PostgreSQL 18 and 16; set PBPS_TEST_PG_DB and PBPS_TEST_PG_OLD_DB"]
fn index_comments_are_set_changed_cleared_and_written_again_after_a_rebuild() {
    let _ = server();
    servers(|url| {
        let own = OwnDatabase::new(url, "comments-index-edits");
        let connection = own.connection();
        index_setup(connection);
        let d = adopted(connection, "comments-index-edits");
        let file = schema_file(&d, "app.docs.yml");
        // Applies one edit of `app.docs.yml` and returns the plan's SQL; the next plan is empty.
        let edit = |from: &str, to: &str| {
            let text = read(&d, "app.docs.yml");
            assert!(text.contains(from), "`{from}` is not in:\n{text}");
            std::fs::write(&file, text.replacen(from, to, 1)).unwrap();
            d.commit();
            let (plan, sql) = plan_sql(&d, connection);
            succeeds(approved_apply(
                &d,
                connection,
                &plan,
                &["--allow", "destructive,constraint"],
            ));
            no_changes(&d, connection);
            sql
        };

        // Change, and set where there was none.
        let sql = edit("description: by body", "description: by the body");
        assert_eq!(sql.matches("COMMENT ON").count(), 1, "{sql}");
        assert!(
            sql.contains("COMMENT ON INDEX \"app\".\"docs_body\" IS E'by the body';"),
            "{sql}"
        );
        assert!(has_comment(connection, "app.docs_body", 0, "by the body"));
        let sql = edit(
            "  docs_bare:\n",
            "  docs_bare:\n    description: \"was bare: 'q'\"\n",
        );
        assert_eq!(sql.matches("COMMENT ON").count(), 1, "{sql}");
        assert!(has_comment(
            connection,
            "app.docs_bare",
            0,
            "was bare: ''q''"
        ));

        // Clear.
        let sql = edit("description: \"was bare: 'q'\"", "description: \"\"");
        assert!(
            sql.contains("COMMENT ON INDEX \"app\".\"docs_bare\" IS NULL;"),
            "{sql}"
        );
        assert_eq!(comments_on(connection, "app.docs_bare"), 0);

        // Undeclared: left as it is, counted, and still there after an apply of another edit.
        std::fs::write(
            &file,
            read(&d, "app.docs.yml").replace("    description: \"\"\n", ""),
        )
        .unwrap();
        d.commit();
        on_server(connection, "COMMENT ON INDEX app.docs_bare IS 'ops note'");
        let said_plan = no_changes(&d, connection);
        assert!(
            said_plan.contains("1 comment in the database is not declared"),
            "{said_plan}"
        );
        let sql = edit("description: by the body", "description: by body again");
        assert_eq!(sql.matches("COMMENT ON").count(), 1, "{sql}");
        assert!(has_comment(connection, "app.docs_bare", 0, "ops note"));

        // A changed definition drops and creates the index: the comment is written after.
        let sql = edit("columns: [body]", "columns: [body, tag]");
        let create = sql.find("CREATE INDEX \"docs_body\"").expect("built again");
        let comment = sql.find("COMMENT ON INDEX \"app\".\"docs_body\"").unwrap();
        assert!(create < comment, "{sql}");
        assert_eq!(sql.matches("COMMENT ON").count(), 1, "{sql}");
        assert!(has_comment(connection, "app.docs_body", 0, "by body again"));
        assert!(has_comment(connection, ODD, 0, ODD_TEXT));
    });
}

/// An approved `rebuild-table` builds a partitioned table's indexes again: the parent's and a
/// partition's own carry their declared comments on the replacements (#2729, DEC-2729.2).
/// Negative: an index with no comment gets none.
#[test]
#[ignore = "needs PostgreSQL 18 and 16; set PBPS_TEST_PG_DB and PBPS_TEST_PG_OLD_DB"]
fn an_approved_rebuild_keeps_the_declared_comments_of_its_indexes() {
    let _ = server();
    servers(|url| {
        let own = OwnDatabase::new(url, "comments-index-rebuild");
        let connection = own.connection();
        on_server(
            connection,
            "CREATE SCHEMA app; \
             CREATE TABLE app.p (k integer NOT NULL, label text) PARTITION BY RANGE (k); \
             CREATE TABLE app.p1 PARTITION OF app.p FOR VALUES FROM (0) TO (10); \
             INSERT INTO app.p VALUES (1, 'a'); \
             CREATE INDEX p_label ON app.p (label); \
             CREATE INDEX p_k ON app.p (k); \
             CREATE INDEX p1_own ON app.p1 (label, k); \
             COMMENT ON INDEX app.p_label IS 'parent index'; \
             COMMENT ON INDEX app.p1_own IS 'own index'",
        );
        let d = adopted(connection, "comments-index-rebuild");
        let file = schema_file(&d, "app.p.yml");
        let text = read(&d, "app.p.yml");
        std::fs::write(
            &file,
            text.replace("  k:\n    type: integer", "  k:\n    type: bigint"),
        )
        .unwrap();
        succeeds(d.run(&[
            "rebuild-table",
            "app.p",
            "--max-rows",
            "10",
            "--reason",
            "maintenance",
        ]));
        d.commit();
        let (plan, sql) = plan_sql(&d, connection);
        assert_eq!(sql.matches("COMMENT ON INDEX").count(), 2, "{sql}");
        succeeds(approved_apply(
            &d,
            connection,
            &plan,
            &["--allow", "destructive,rename,constraint,narrowing,revoke"],
        ));
        assert!(has_comment(connection, "app.p_label", 0, "parent index"));
        assert!(has_comment(connection, "app.p1_own", 0, "own index"));
        assert_eq!(comments_on(connection, "app.p_k"), 0);
        assert_eq!(scalar(connection, "SELECT count(*) FROM app.p"), 1);
        no_changes(&d, connection);
    });
}

/// A pass after the differ can drop and create an index its declaration never changed: a
/// function an expression index calls is made again with another return type, and the index
/// goes with it. The declared comment is written on the new index (#2729, DEC-2729.2).
#[test]
#[ignore = "needs PostgreSQL 18 and 16; set PBPS_TEST_PG_DB and PBPS_TEST_PG_OLD_DB"]
fn an_index_made_again_around_a_rebuilt_function_keeps_its_declared_comment() {
    let _ = server();
    servers(|url| {
        let own = OwnDatabase::new(url, "comments-index-woven");
        let connection = own.connection();
        on_server(
            connection,
            "CREATE SCHEMA app; \
             CREATE FUNCTION app.f(i integer) RETURNS integer LANGUAGE sql IMMUTABLE \
                 SET search_path = pg_catalog AS 'SELECT i'; \
             CREATE TABLE app.t (a integer); \
             INSERT INTO app.t VALUES (1); \
             CREATE INDEX t_f ON app.t (app.f(a)); \
             COMMENT ON INDEX app.t_f IS 'by f'",
        );
        let d = adopted(connection, "comments-index-woven");
        let routine = std::fs::read_dir(d.dir.join("schema"))
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .find(|path| {
                std::fs::read_to_string(path).is_ok_and(|text| text.starts_with("function: app.f("))
            })
            .expect("the pulled function");
        let text = std::fs::read_to_string(&routine).unwrap();
        let wider = text.replace("RETURNS integer", "RETURNS bigint");
        assert_ne!(wider, text, "{text}");
        std::fs::write(&routine, wider).unwrap();
        d.commit();
        let (plan, sql) = plan_sql(&d, connection);
        let create = sql.find("CREATE INDEX \"t_f\"").expect("made again");
        let comment = sql
            .find("COMMENT ON INDEX \"app\".\"t_f\" IS E'by f';")
            .unwrap_or_else(|| panic!("no comment:\n{sql}"));
        assert!(create < comment, "{sql}");
        succeeds(approved_apply(
            &d,
            connection,
            &plan,
            &["--allow", "destructive,constraint,revoke"],
        ));
        assert!(has_comment(connection, "app.t_f", 0, "by f"));
        no_changes(&d, connection);
    });
}
