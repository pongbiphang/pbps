//! Table and column comments through the tool (#2729 PR A, DEC-2729.1): a pulled project
//! starts in sync and rebuilds an equal database; one statement per edit; a comment nothing
//! declares is left alone and counted; `description: ""` removes one; the bytes of a comment
//! survive pull, file and apply; a rename keeps a comment and a rename beside an edit plans one
//! statement under the final name; a partition's comment is its own; the closing guard refuses
//! another session's edit of a comment the plan wrote. Each case runs on both pinned engines.
use super::{
    Demo, OwnDatabase, approved_apply, code, connected_artifact, latest_snapshot, on_server,
    scalar, server, stderr, stdout, succeeds, text_of,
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
                "1 comment in the database is not declared; pbps leaves them as they are, except"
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

/// A partitioned parent with an index, and an ordinary table of its shape: `t_id` matches the
/// parent's index, which an attach takes as its clone, and `t_v` stays the table's own. `app.w`
/// is not of the parent's shape.
const MOVABLE: &str = "CREATE SCHEMA app; \
    CREATE TABLE app.p (id integer NOT NULL, v integer) PARTITION BY RANGE (id); \
    CREATE INDEX p_id ON app.p (id); \
    CREATE TABLE app.p1 PARTITION OF app.p FOR VALUES FROM (0) TO (10); \
    CREATE TABLE app.t (id integer NOT NULL, v integer); \
    CREATE INDEX t_id ON app.t (id); \
    CREATE INDEX t_v ON app.t (v); \
    CREATE TABLE app.w (id integer NOT NULL, v text); \
    CREATE INDEX w_v ON app.w (v); \
    COMMENT ON INDEX app.w_v IS 'not movable'";

const MOVE: [&str; 2] = ["--allow", "destructive,rename,constraint"];

/// `app.t`'s own file and the parent's, as pulled, to come back to after a detach.
struct Ordinary {
    parent: String,
    table: String,
}

impl Ordinary {
    fn of(d: &Demo) -> Self {
        Self {
            parent: read(d, "app.p.yml"),
            table: read(d, "app.t.yml"),
        }
    }

    fn write(&self, d: &Demo) {
        std::fs::write(schema_file(d, "app.p.yml"), &self.parent).unwrap();
        std::fs::write(schema_file(d, "app.t.yml"), &self.table).unwrap();
    }

    /// `app.t` declared a partition of `app.p` that keeps its own `t_v`, with `own` lines
    /// added to that index.
    fn write_attached(&self, d: &Demo, own: &str) {
        std::fs::remove_file(schema_file(d, "app.t.yml")).unwrap();
        let parent = format!(
            "{}\n  t:\n    from: [10]\n    to: [20]\n    indexes:\n      t_v:\n        \
             columns: [v]\n{own}",
            self.parent.trim_end()
        );
        std::fs::write(schema_file(d, "app.p.yml"), parent).unwrap();
    }
}

fn is_inherited(connection: &str, relation: &str) -> bool {
    scalar(
        connection,
        &format!("SELECT count(*) FROM pg_inherits WHERE inhrelid = '{relation}'::regclass"),
    ) == 1
}

fn refused_saying(d: &Demo, what: &str) {
    let out = d.run(&["plan"]);
    assert_ne!(code(&out), 0, "{}", said(&out));
    assert!(said(&out).contains(what), "{}", said(&out));
}

/// A comment on a table's own index never decides whether the table attaches or the partition
/// detaches (DEC-2729.2), whether the declarations manage it or not, and the index keeps it
/// through both. Negatives: a shape that is not the parent's is refused beside the same comment.
#[test]
#[ignore = "needs PostgreSQL 18 and 16; set PBPS_TEST_PG_DB and PBPS_TEST_PG_OLD_DB"]
fn a_commented_own_index_does_not_refuse_an_attach_or_a_detach() {
    let _ = server();
    servers(|url| {
        for managed in [true, false] {
            let own = OwnDatabase::new(url, "comments-move");
            let connection = own.connection();
            on_server(connection, MOVABLE);
            on_server(connection, "COMMENT ON INDEX app.t_v IS 'own index'");
            let d = adopted(connection, "comments-move");
            let mut files = Ordinary::of(&d);
            assert!(
                files.table.contains("description: own index"),
                "{}",
                files.table
            );
            if !managed {
                files.table = files
                    .table
                    .lines()
                    .filter(|line| !line.contains("description:"))
                    .map(|line| [line, "\n"].concat())
                    .collect();
                files.write(&d);
                d.commit();
            }
            let comment = if managed {
                "        description: own index\n"
            } else {
                ""
            };

            // Negative: a table whose columns are not the parent's, its index commented.
            let wide = read(&d, "app.w.yml");
            std::fs::remove_file(schema_file(&d, "app.w.yml")).unwrap();
            let parent = format!(
                "{}\n  w:\n    from: [20]\n    to: [30]\n",
                files.parent.trim_end()
            );
            std::fs::write(schema_file(&d, "app.p.yml"), parent).unwrap();
            refused_saying(&d, "its column `v` is not its parent's");
            std::fs::write(schema_file(&d, "app.w.yml"), wide).unwrap();
            files.write(&d);

            files.write_attached(&d, comment);
            let path = connected_artifact(&d, connection, false);
            succeeds(approved_apply(&d, connection, &path, &MOVE));
            assert!(is_inherited(connection, "app.t"));
            assert!(is_inherited(connection, "app.t_id"), "adopted as the clone");
            assert!(!is_inherited(connection, "app.t_v"), "its own");
            assert!(has_comment(connection, "app.t_v", 0, "own index"));
            no_changes(&d, connection);

            // Negative: detached into a setting that is neither its parent's nor its own.
            let attached = read(&d, "app.p.yml");
            files.write(&d);
            std::fs::write(
                schema_file(&d, "app.t.yml"),
                files.table.clone() + "unlogged: true\n",
            )
            .unwrap();
            refused_saying(&d, "declares a setting or `data:`");
            std::fs::write(schema_file(&d, "app.p.yml"), attached).unwrap();

            files.write(&d);
            let path = connected_artifact(&d, connection, false);
            succeeds(approved_apply(&d, connection, &path, &MOVE));
            assert!(!is_inherited(connection, "app.t"));
            assert!(has_comment(connection, "app.t_v", 0, "own index"));
            no_changes(&d, connection);
            succeeds(d.run(&["verify", "--db", connection]));
        }
    });
}

/// Attaches `app.t` and detaches it again, each time first with an event trigger standing in for
/// a session that runs `writer` (quoted for a literal) during the apply, which must be refused
/// saying `refusal` and roll back, then with no other writer. `commented` is what `writer`
/// comments on.
fn refused_through_a_move(
    d: &Demo,
    connection: &str,
    writer: &str,
    refusal: &str,
    commented: &str,
) {
    let files = Ordinary::of(d);
    for attaching in [true, false] {
        if attaching {
            files.write_attached(d, "");
        } else {
            files.write(d);
        }
        let path = connected_artifact(d, connection, false);
        on_server(
            connection,
            &format!(
                "CREATE FUNCTION public.pbps_concurrent_move() RETURNS event_trigger \
                 LANGUAGE plpgsql AS $$ BEGIN EXECUTE '{writer}'; END $$; \
                 CREATE EVENT TRIGGER pbps_concurrent_move ON ddl_command_end \
                 WHEN TAG IN ('ALTER TABLE') EXECUTE FUNCTION public.pbps_concurrent_move()"
            ),
        );
        let refused = approved_apply(d, connection, &path, &MOVE);
        on_server(
            connection,
            "DROP EVENT TRIGGER pbps_concurrent_move; DROP FUNCTION public.pbps_concurrent_move()",
        );
        assert_ne!(code(&refused), 0, "{}", said(&refused));
        assert!(said(&refused).contains(refusal), "{}", said(&refused));
        assert_eq!(is_inherited(connection, "app.t"), !attaching, "rolled back");
        assert_eq!(comments_on(connection, commented), 0, "rolled back");
        succeeds(approved_apply(d, connection, &path, &MOVE));
        assert_eq!(is_inherited(connection, "app.t"), attaching);
        no_changes(d, connection);
    }
}

/// Another session's comment on an own index that an attach or a detach leaves alone is refused
/// at the close, and the apply rolls back (DEC-2729.2); an event trigger stands in for that
/// session. Negative: the same plan with no other writer applies.
#[test]
#[ignore = "needs PostgreSQL 18 and 16; set PBPS_TEST_PG_DB and PBPS_TEST_PG_OLD_DB"]
fn another_sessions_comment_on_an_own_index_refuses_an_attach_and_a_detach() {
    let _ = server();
    servers(|url| {
        let own = OwnDatabase::new(url, "comments-move-guard");
        let connection = own.connection();
        on_server(connection, MOVABLE);
        let d = adopted(connection, "comments-move-guard");
        refused_through_a_move(
            &d,
            connection,
            "COMMENT ON INDEX app.t_v IS ''someone else''",
            "index `t_v` has a comment other than the one this plan leaves",
            "app.t_v",
        );
    });
}

/// Another session's comment on the table an attach or a detach moves is refused at the close,
/// and the apply rolls back (DEC-2729.2): both reads hold it, as the table's shape is not what
/// holds a comment. Negative: the same plan with no other writer applies.
#[test]
#[ignore = "needs PostgreSQL 18 and 16; set PBPS_TEST_PG_DB and PBPS_TEST_PG_OLD_DB"]
fn another_sessions_comment_on_the_table_refuses_an_attach_and_a_detach() {
    let _ = server();
    servers(|url| {
        let own = OwnDatabase::new(url, "comments-move-table");
        let connection = own.connection();
        on_server(connection, MOVABLE);
        let d = adopted(connection, "comments-move-table");
        refused_through_a_move(
            &d,
            connection,
            "COMMENT ON TABLE app.t IS ''someone else''",
            "app.t has a comment other than the one this plan sets",
            "app.t",
        );
    });
}

/// A comment on a table outside the rebuilt tree that the declarations do not hold is no
/// "unrelated schema edit" (DEC-2729.2), and the database keeps it. Negatives: one the revision
/// edits still is one, since the rebuild's plan writes nothing outside the tree, and so is a
/// column added to that table. A type's comment is held the same way (DEC-2729.4): an enum's
/// description the revision edits is refused, and the one the database holds, declared, is not.
#[test]
#[ignore = "needs PostgreSQL 18 and 16; set PBPS_TEST_PG_DB and PBPS_TEST_PG_OLD_DB"]
fn a_comment_outside_the_tree_does_not_refuse_an_approved_rebuild() {
    let _ = server();
    servers(|url| {
        let own = OwnDatabase::new(url, "comments-beside-rebuild");
        let connection = own.connection();
        on_server(
            connection,
            "CREATE SCHEMA app; \
             CREATE TABLE app.p (k integer NOT NULL, label text) PARTITION BY RANGE (k); \
             CREATE TABLE app.p1 PARTITION OF app.p FOR VALUES FROM (0) TO (10); \
             CREATE TABLE app.o (id integer, v integer); \
             CREATE INDEX o_v ON app.o (v); \
             COMMENT ON TABLE app.o IS 'ops table'; \
             COMMENT ON INDEX app.o_v IS 'ops index'; \
             COMMENT ON COLUMN app.o.v IS 'ops column'; \
             CREATE TYPE app.mood AS ENUM ('ok', 'sad'); \
             COMMENT ON TYPE app.mood IS 'ops type'",
        );
        let d = adopted(connection, "comments-beside-rebuild");
        let pulled = read(&d, "app.o.yml");
        assert!(
            pulled.contains("ops index") && pulled.contains("ops column"),
            "{pulled}"
        );
        // All three leave the declarations in the revision that asks for the rebuild.
        let beside: String = pulled
            .lines()
            .filter(|line| !line.contains("ops "))
            .map(|line| [line, "\n"].concat())
            .collect();
        let p = read(&d, "app.p.yml");
        std::fs::write(
            schema_file(&d, "app.p.yml"),
            p.replace("  k:\n    type: integer", "  k:\n    type: bigint"),
        )
        .unwrap();
        let rebuild = [
            "rebuild-table",
            "app.p",
            "--max-rows",
            "10",
            "--reason",
            "maintenance",
        ];
        let wider = beside.replacen("columns:\n", "columns:\n  extra:\n    type: text\n", 1);
        let edited = pulled.replace("ops table", "edited table");
        for unrelated in [wider, edited] {
            std::fs::write(schema_file(&d, "app.o.yml"), unrelated).unwrap();
            let refused = d.run(&rebuild);
            assert_ne!(code(&refused), 0, "{}", said(&refused));
            assert!(
                said(&refused).contains("unrelated schema edits"),
                "{}",
                said(&refused)
            );
        }
        // A type's comment is held as a table's (DEC-2729.4): the revision that declares the
        // one the database holds asks for nothing, and one it edits is an edit.
        let mood = read(&d, "app.mood.type.yml");
        assert!(mood.contains("ops type"), "{mood}");
        std::fs::write(schema_file(&d, "app.o.yml"), &beside).unwrap();
        std::fs::write(
            schema_file(&d, "app.mood.type.yml"),
            mood.replace("ops type", "edited type"),
        )
        .unwrap();
        let refused = d.run(&rebuild);
        assert_ne!(code(&refused), 0, "{}", said(&refused));
        assert!(
            said(&refused).contains("unrelated schema edits"),
            "{}",
            said(&refused)
        );
        std::fs::write(schema_file(&d, "app.mood.type.yml"), mood).unwrap();
        succeeds(d.run(&rebuild));
        d.commit();
        let (plan, sql) = plan_sql(&d, connection);
        assert!(!sql.contains("\"app\".\"o\""), "{sql}");
        succeeds(approved_apply(
            &d,
            connection,
            &plan,
            &["--allow", "destructive,rename,constraint,narrowing,revoke"],
        ));
        assert!(has_comment(connection, "app.o", 0, "ops table"));
        assert!(has_comment(connection, "app.o", 2, "ops column"));
        assert!(has_comment(connection, "app.o_v", 0, "ops index"));
        no_changes(&d, connection);
    });
}

/// A constraint whose name needs quoting, in SQL and inside a literal.
const ODD_CK_SQL: &str = r#""Odd ""name"" 'ck'""#;
const ODD_CK: &str = r#"Odd "name" ''ck''"#;

/// Whether constraint `name` on `table` carries exactly `text`.
fn constraint_comment(connection: &str, table: &str, name: &str, text: &str) -> bool {
    scalar(
        connection,
        &format!(
            "SELECT count(*) FROM pg_description d JOIN pg_constraint k ON k.oid = d.objoid \
             WHERE d.classoid = 'pg_constraint'::regclass AND k.conrelid = '{table}'::regclass \
             AND k.conname = '{name}' AND d.description = '{text}'"
        ),
    ) == 1
}

/// How many of `table`'s constraints have a comment.
fn constraint_comments(connection: &str, table: &str) -> i64 {
    scalar(
        connection,
        &format!(
            "SELECT count(*) FROM pg_description d JOIN pg_constraint k ON k.oid = d.objoid \
             WHERE d.classoid = 'pg_constraint'::regclass AND k.conrelid = '{table}'::regclass"
        ),
    )
}

/// A comment nobody declared stays on a constraint the plan leaves alone, and goes with one
/// the plan drops and makes again under the same name: the note says both, with the remedy, and
/// declaring it keeps it (#3304).
#[test]
#[ignore = "needs PostgreSQL 18 and 16; set PBPS_TEST_PG_DB and PBPS_TEST_PG_OLD_DB"]
fn an_undeclared_comment_on_a_replaced_check_is_not_kept_and_the_note_says_so() {
    let _ = server();
    servers(|url| {
        let own = OwnDatabase::new(url, "comments-replaced");
        let connection = own.connection();
        on_server(
            connection,
            "CREATE SCHEMA app; \
             CREATE TABLE app.t (a integer NOT NULL, CONSTRAINT t_ck CHECK (a > 0))",
        );
        let d = adopted(connection, "comments-replaced");
        on_server(
            connection,
            "COMMENT ON CONSTRAINT t_ck ON app.t IS 'ops note'",
        );
        let note = "1 comment in the database is not declared; pbps leaves them as they are, \
                    except one on an object a plan drops and makes again, which is not kept: \
                    declare it as a `description` to keep it.";
        let left = no_changes(&d, connection);
        assert!(left.contains(note), "{left}");
        assert_eq!(constraint_comments(connection, "app.t"), 1);

        let file = schema_file(&d, "app.t.yml");
        let text = read(&d, "app.t.yml");
        assert!(text.contains("a > 0"), "{text}");
        std::fs::write(&file, text.replace("a > 0", "a > 1")).unwrap();
        d.commit();
        let said_plan = succeeds(d.run(&["plan", "--db", connection]));
        assert!(stdout(&said_plan).contains(note), "{}", said(&said_plan));
        let (plan, sql) = plan_sql(&d, connection);
        assert!(!sql.contains("COMMENT ON"), "{sql}");
        succeeds(approved_apply(
            &d,
            connection,
            &plan,
            &["--allow", "destructive,constraint,narrowing"],
        ));
        assert_eq!(constraint_comments(connection, "app.t"), 0);
    });
}

/// Every constraint kind with a comment, one name and text that need quoting and one check
/// with none; a partitioned parent's, a partition's own, a clone's and an inherited check's.
fn constraint_setup(connection: &str) {
    on_server(
        connection,
        &format!(
            "CREATE SCHEMA app; \
             CREATE TABLE app.ref (id integer CONSTRAINT ref_pk PRIMARY KEY); \
             CREATE TABLE app.docs (id integer, code integer NOT NULL, n integer, \
               CONSTRAINT docs_pk PRIMARY KEY (id), CONSTRAINT docs_code UNIQUE (code), \
               CONSTRAINT docs_fk FOREIGN KEY (n) REFERENCES app.ref (id), \
               CONSTRAINT {ODD_CK_SQL} CHECK (n > 0), CONSTRAINT docs_bare CHECK (n < 1000), \
               CONSTRAINT docs_ex EXCLUDE USING btree (n WITH =)); \
             COMMENT ON CONSTRAINT docs_pk ON app.docs IS 'the key'; \
             COMMENT ON CONSTRAINT docs_code ON app.docs IS 'one code'; \
             COMMENT ON CONSTRAINT docs_fk ON app.docs IS 'the reference'; \
             COMMENT ON CONSTRAINT {ODD_CK_SQL} ON app.docs IS E'it''s \"odd\" \\\\ here'; \
             COMMENT ON CONSTRAINT docs_ex ON app.docs IS 'no overlap'; \
             CREATE TABLE app.ev (id integer, at integer, n integer, \
               CONSTRAINT ev_pk PRIMARY KEY (id, at), CONSTRAINT ev_ck CHECK (id > 0), \
               CONSTRAINT ev_fk FOREIGN KEY (n) REFERENCES app.ref (id)) \
               PARTITION BY RANGE (at); \
             CREATE TABLE app.ev_1 PARTITION OF app.ev FOR VALUES FROM (0) TO (10); \
             ALTER TABLE app.ev_1 ADD CONSTRAINT own_ck CHECK (n > 1), \
               ADD CONSTRAINT own_fk FOREIGN KEY (id) REFERENCES app.ref (id), \
               ADD CONSTRAINT own_ex EXCLUDE USING btree (n WITH =); \
             COMMENT ON CONSTRAINT ev_pk ON app.ev IS 'parent key'; \
             COMMENT ON CONSTRAINT ev_ck ON app.ev IS 'parent check'; \
             COMMENT ON CONSTRAINT ev_fk ON app.ev IS 'parent reference'; \
             COMMENT ON CONSTRAINT own_ck ON app.ev_1 IS 'own check'; \
             COMMENT ON CONSTRAINT own_fk ON app.ev_1 IS 'own reference'; \
             COMMENT ON CONSTRAINT own_ex ON app.ev_1 IS 'own exclusion'; \
             COMMENT ON CONSTRAINT ev_1_pkey ON app.ev_1 IS 'a clone'; \
             COMMENT ON CONSTRAINT ev_ck ON app.ev_1 IS 'inherited'"
        ),
    );
}

/// Pulled, a database with constraint comments plans nothing and rebuilds the same comments,
/// of every kind, on a table, a partitioned parent and a partition's own (#2729). Negatives: a
/// clone's and an inherited check's are not written, only named by the pull, and a constraint
/// with no comment gets none.
#[test]
#[ignore = "needs PostgreSQL 18 and 16; set PBPS_TEST_PG_DB and PBPS_TEST_PG_OLD_DB"]
fn a_pulled_projects_constraint_comments_are_in_sync_and_rebuild_the_same() {
    let _ = server();
    servers(|url| {
        let own = OwnDatabase::new(url, "comments-constraint-trip");
        let connection = own.connection();
        constraint_setup(connection);
        let d = Demo::new("comments-constraint-trip");
        let pulled = said(&succeeds(d.run(&["pull", "--db", connection])));
        for unheld in ["ev_1_pkey on app.ev_1", "ev_ck on app.ev_1"] {
            assert!(pulled.contains(unheld), "{unheld} is named:\n{pulled}");
        }
        for held in ["docs_pk on app.docs", "ev_pk on app.ev`", "own_ck on"] {
            assert!(!pulled.contains(held), "{held} is held:\n{pulled}");
        }
        d.commit();
        succeeds(d.run(&["baseline", "--db", connection, "--reason", "adopt"]));
        let docs = read(&d, "app.docs.yml");
        assert_eq!(docs.matches("description:").count(), 5, "{docs}");
        let ev = read(&d, "app.ev.yml");
        assert_eq!(ev.matches("description:").count(), 6, "{ev}");
        assert!(!ev.contains("a clone") && !ev.contains("inherited"), "{ev}");
        let plan = no_changes(&d, connection);
        assert!(!plan.contains("not declared"), "{plan}");
        succeeds(d.run(&["verify", "--db", connection]));

        let target = OwnDatabase::new(url, "comments-constraint-rebuilt");
        let db = target.connection();
        on_server(db, "CREATE SCHEMA app");
        succeeds(d.run(&["baseline", "--db", db, "--reason", "empty database"]));
        let plan_file = artifact(&d, db);
        succeeds(approved_apply(
            &d,
            db,
            &plan_file,
            &["--allow", "constraint"],
        ));
        for (table, name, text) in [
            ("app.docs", "docs_pk", "the key"),
            ("app.docs", "docs_code", "one code"),
            ("app.docs", "docs_fk", "the reference"),
            ("app.docs", ODD_CK, ODD_TEXT),
            ("app.docs", "docs_ex", "no overlap"),
            ("app.ev", "ev_pk", "parent key"),
            ("app.ev", "ev_ck", "parent check"),
            ("app.ev", "ev_fk", "parent reference"),
            ("app.ev_1", "own_ck", "own check"),
            ("app.ev_1", "own_fk", "own reference"),
            ("app.ev_1", "own_ex", "own exclusion"),
        ] {
            assert!(constraint_comment(db, table, name, text), "{table} {name}");
        }
        assert_eq!(constraint_comments(db, "app.docs"), 5);
        assert_eq!(constraint_comments(db, "app.ev_1"), 3);
        no_changes(&d, db);
        let again = Demo::new("comments-constraint-trip-again");
        succeeds(again.run(&["pull", "--db", db]));
        for file in ["app.docs.yml", "app.ev.yml"] {
            assert_eq!(read(&again, file), read(&d, file), "{file}");
        }
    });
}

/// A constraint's comment is set, changed and cleared by one statement each; one nothing
/// declares survives an apply and is counted; a constraint replaced or renamed gets its
/// declared comment after the add; a primary key declared without a name gets its comment on
/// a table the plan creates.
#[test]
#[ignore = "needs PostgreSQL 18 and 16; set PBPS_TEST_PG_DB and PBPS_TEST_PG_OLD_DB"]
fn constraint_comments_are_set_changed_cleared_and_written_again_after_a_replacement() {
    let _ = server();
    servers(|url| {
        let own = OwnDatabase::new(url, "comments-constraint-edits");
        let connection = own.connection();
        constraint_setup(connection);
        let d = adopted(connection, "comments-constraint-edits");
        let file = schema_file(&d, "app.docs.yml");
        let apply = |connection: &str| {
            // A created table needs its identity minted before the commit.
            succeeds(d.run(&["plan"]));
            d.commit();
            let (plan, sql) = plan_sql(&d, connection);
            succeeds(approved_apply(
                &d,
                connection,
                &plan,
                &["--allow", "destructive,constraint,rename"],
            ));
            no_changes(&d, connection);
            sql
        };
        // Applies one edit of `app.docs.yml` and returns the plan's SQL; the next plan is empty.
        let edit = |from: &str, to: &str| {
            let text = read(&d, "app.docs.yml");
            assert!(text.contains(from), "`{from}` is not in:\n{text}");
            std::fs::write(&file, text.replacen(from, to, 1)).unwrap();
            apply(connection)
        };

        for (from, to, name) in [
            ("the key", "the key edited", "docs_pk"),
            ("one code", "one code edited", "docs_code"),
            ("the reference", "the reference edited", "docs_fk"),
            ("no overlap", "no overlap edited", "docs_ex"),
        ] {
            let sql = edit(from, to);
            assert_eq!(sql.matches("COMMENT ON").count(), 1, "{name}: {sql}");
            assert!(constraint_comment(connection, "app.docs", name, to));
        }
        // Set where there was none, then clear.
        let sql = edit(
            "  docs_bare: (n < 1000)\n",
            "  docs_bare:\n    expression: (n < 1000)\n    description: was bare\n",
        );
        assert_eq!(sql.matches("COMMENT ON").count(), 1, "{sql}");
        assert!(!sql.contains("DROP CONSTRAINT"), "{sql}");
        assert!(constraint_comment(
            connection,
            "app.docs",
            "docs_bare",
            "was bare"
        ));
        let sql = edit("description: was bare", "description: \"\"");
        assert!(
            sql.contains("COMMENT ON CONSTRAINT \"docs_bare\" ON \"app\".\"docs\" IS NULL;"),
            "{sql}"
        );

        // Undeclared: left as it is, counted, and still there after another edit.
        std::fs::write(
            &file,
            read(&d, "app.docs.yml").replace("    description: \"\"\n", ""),
        )
        .unwrap();
        d.commit();
        on_server(
            connection,
            "COMMENT ON CONSTRAINT docs_bare ON app.docs IS 'ops note'",
        );
        let said_plan = no_changes(&d, connection);
        assert!(
            said_plan.contains("1 comment in the database is not declared"),
            "{said_plan}"
        );
        edit("the key edited", "the key again");
        assert!(constraint_comment(
            connection,
            "app.docs",
            "docs_bare",
            "ops note"
        ));

        // A replaced definition: the comment is written after the add.
        for (from, to, name, text) in [
            (
                "columns: [id]",
                "columns: [id, code]",
                "docs_pk",
                "the key again",
            ),
            ("n > 0", "n > 1", ODD_CK, ODD_TEXT),
        ] {
            let sql = edit(from, to);
            let dropped = sql.find("DROP CONSTRAINT").expect("replaced");
            let comment = sql.find("COMMENT ON CONSTRAINT").expect("written again");
            assert!(dropped < comment, "{sql}");
            assert!(
                constraint_comment(connection, "app.docs", name, text),
                "{name}"
            );
        }
        // A rename of a constraint is a drop and an add; the comment is stated under the new
        // name.
        let sql = edit("  docs_code:", "  docs_code2:");
        assert!(
            sql.contains("ON \"app\".\"docs\" IS E'one code edited';"),
            "{sql}"
        );
        assert!(constraint_comment(
            connection,
            "app.docs",
            "docs_code2",
            "one code edited"
        ));

        // A created table, its key unnamed: the statement finds the name the engine gave.
        std::fs::write(
            schema_file(&d, "app.fresh.yml"),
            "table: app.fresh\ncolumns:\n  id:\n    type: integer\n    nullable: false\n\
             primary_key:\n  columns: [id]\n  description: \"it's the %I key\"\n\
             checks:\n  fresh_ck:\n    expression: id > 0\n    description: positive\n",
        )
        .unwrap();
        apply(connection);
        assert!(constraint_comment(
            connection,
            "app.fresh",
            "fresh_pkey",
            "it''s the %I key"
        ));
        assert!(constraint_comment(
            connection,
            "app.fresh",
            "fresh_ck",
            "positive"
        ));
    });
}

/// An approved `rebuild-table` makes a partitioned tree's constraints again, the primary key
/// among them, and each gets its declared comment: the parent's and a partition's own (#2729).
/// Negative: the next plan is empty and the clones get none.
#[test]
#[ignore = "needs PostgreSQL 18 and 16; set PBPS_TEST_PG_DB and PBPS_TEST_PG_OLD_DB"]
fn an_approved_rebuild_keeps_the_declared_comments_of_its_constraints() {
    let _ = server();
    servers(|url| {
        let own = OwnDatabase::new(url, "comments-constraint-rebuild");
        let connection = own.connection();
        on_server(
            connection,
            "CREATE SCHEMA app; \
             CREATE TABLE app.ref (id integer CONSTRAINT ref_pk PRIMARY KEY); \
             INSERT INTO app.ref VALUES (1), (2); \
             CREATE TABLE app.p (k integer NOT NULL, n integer NOT NULL, \
               CONSTRAINT p_pk PRIMARY KEY (k), CONSTRAINT p_ck CHECK (n > 0), \
               CONSTRAINT p_fk FOREIGN KEY (n) REFERENCES app.ref (id)) PARTITION BY RANGE (k); \
             CREATE TABLE app.p1 PARTITION OF app.p FOR VALUES FROM (0) TO (10); \
             ALTER TABLE app.p1 ADD CONSTRAINT p1_own CHECK (n < 100); \
             ALTER TABLE app.p1 ADD CONSTRAINT p1_quiet CHECK (n > -100); \
             INSERT INTO app.p VALUES (1, 2); \
             COMMENT ON CONSTRAINT p_pk ON app.p IS 'the key'; \
             COMMENT ON CONSTRAINT p_ck ON app.p IS 'the check'; \
             COMMENT ON CONSTRAINT p_fk ON app.p IS 'the reference'; \
             COMMENT ON CONSTRAINT p1_own ON app.p1 IS 'own check'",
        );
        let d = adopted(connection, "comments-constraint-rebuild");
        let file = schema_file(&d, "app.p.yml");
        // One check of the partition, which has no comment, is declared to have none.
        let text = read(&d, "app.p.yml");
        let bare = "      p1_quiet: \"(n > '-100'::integer)\"\n";
        assert!(text.contains(bare), "{text}");
        let text = text.replace(
            bare,
            "      p1_quiet:\n        expression: \"(n > '-100'::integer)\"\n        description: \"\"\n",
        );
        // And one column, which has none either.
        let column = "  \"n\":\n    type: integer\n";
        assert!(text.contains(column), "{text}");
        let text = text.replace(column, &format!("{column}    description: \"\"\n"));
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
        assert!(sql.contains("COMMENT ON CONSTRAINT"), "{sql}");
        let before = scalar(connection, "SELECT 'app.p'::regclass::oid::bigint");
        let allow = ["--allow", "destructive,rename,constraint,narrowing,revoke"];
        // A saved plan edited so that the key's comment names the check is refused before
        // anything runs, its checksum approved or not (#3304).
        let mut edited: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&plan).unwrap()).unwrap();
        let key = edited["changes"]["changes"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .filter(|change| change["op"] == "set_comment")
            .map(|change| &mut change["target"]["constraint"])
            .find(|constraint| constraint["type"] == "primary_key")
            .expect("the key's comment");
        key["name"] = "p_ck".into();
        let aimed_at_the_check = d.dir.join("aimed-at-the-check.json");
        std::fs::write(
            &aimed_at_the_check,
            serde_json::to_string_pretty(&edited).unwrap(),
        )
        .unwrap();
        let out = approved_apply(&d, connection, &aimed_at_the_check, &allow);
        assert!(
            !out.status.success() && said(&out).contains("cannot be admitted"),
            "{}",
            said(&out)
        );
        // So is one that writes the check's comment and then clears it: the text held is the
        // last one, which no write before it answers for.
        let mut edited: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&plan).unwrap()).unwrap();
        let steps = edited["changes"]["changes"].as_array_mut().unwrap();
        let at = steps
            .iter()
            .position(|change| {
                change["op"] == "set_comment" && change["target"]["constraint"]["name"] == "p_ck"
            })
            .expect("the check's comment");
        let mut clear = steps[at].clone();
        clear["text"] = serde_json::Value::Null;
        steps.insert(at + 1, clear);
        let cleared = d.dir.join("written-then-cleared.json");
        std::fs::write(&cleared, serde_json::to_string_pretty(&edited).unwrap()).unwrap();
        let out = approved_apply(&d, connection, &cleared, &allow);
        assert!(
            !out.status.success() && said(&out).contains("lost its declared comment"),
            "{}",
            said(&out)
        );
        // So is one that writes text on the check declared to have none.
        let mut edited: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&plan).unwrap()).unwrap();
        let steps = edited["changes"]["changes"].as_array_mut().unwrap();
        let at = steps
            .iter()
            .position(|change| {
                change["op"] == "set_comment" && change["target"]["constraint"]["name"] == "p1_own"
            })
            .expect("the partition's own check's comment");
        let mut stray = steps[at].clone();
        stray["target"]["constraint"]["name"] = "p1_quiet".into();
        stray["text"] = "stray".into();
        steps.insert(at + 1, stray);
        let written_over = d.dir.join("written-over-the-empty.json");
        std::fs::write(
            &written_over,
            serde_json::to_string_pretty(&edited).unwrap(),
        )
        .unwrap();
        let out = approved_apply(&d, connection, &written_over, &allow);
        assert!(
            !out.status.success() && said(&out).contains("lost its declared comment"),
            "applied={}\n{}",
            out.status.success(),
            said(&out)
        );
        // And one that writes on the column declared `""` after the swap, under the table's
        // own name, with no step on it before.
        let mut edited: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&plan).unwrap()).unwrap();
        let uid = edited["ids"]["columns"]
            .as_object()
            .and_then(|columns| columns.iter().find(|(_, name)| *name == "app.p.n"))
            .map(|(uid, _)| uid.clone())
            .unwrap_or_else(|| panic!("{}", edited["ids"]));
        let steps = edited["changes"]["changes"].as_array_mut().unwrap();
        let mut stray = steps
            .iter()
            .find(|change| change["op"] == "set_comment")
            .expect("a comment step")
            .clone();
        stray["target"] = serde_json::json!({"kind": "column", "uid": uid, "column": "app.p.n"});
        stray["text"] = "stray".into();
        steps.push(stray);
        let after_the_swap = d.dir.join("written-after-the-swap.json");
        std::fs::write(
            &after_the_swap,
            serde_json::to_string_pretty(&edited).unwrap(),
        )
        .unwrap();
        let out = approved_apply(&d, connection, &after_the_swap, &allow);
        assert!(
            !out.status.success() && said(&out).contains("lost its declared comment"),
            "applied={}\n{}",
            out.status.success(),
            said(&out)
        );
        succeeds(approved_apply(&d, connection, &plan, &allow));
        assert_ne!(
            scalar(connection, "SELECT 'app.p'::regclass::oid::bigint"),
            before,
            "rebuilt"
        );
        for (table, name, text) in [
            ("app.p", "p_pk", "the key"),
            ("app.p", "p_ck", "the check"),
            ("app.p", "p_fk", "the reference"),
            ("app.p1", "p1_own", "own check"),
        ] {
            assert!(
                constraint_comment(connection, table, name, text),
                "{table} {name}"
            );
        }
        assert_eq!(constraint_comments(connection, "app.p1"), 1);
        no_changes(&d, connection);
    });
}

/// As [`MOVABLE`], with checks: `p_ck` matches the parent's, which an attach takes as its
/// inherited copy, and `t_own` stays the table's own. Both are commented.
const MOVABLE_CHECKS: &str = "CREATE SCHEMA app; \
    CREATE TABLE app.p (id integer NOT NULL, v integer, CONSTRAINT p_ck CHECK (v > 0)) \
      PARTITION BY RANGE (id); \
    CREATE TABLE app.p1 PARTITION OF app.p FOR VALUES FROM (0) TO (10); \
    CREATE TABLE app.t (id integer NOT NULL, v integer, CONSTRAINT p_ck CHECK (v > 0), \
      CONSTRAINT t_own CHECK (v < 100)); \
    COMMENT ON CONSTRAINT p_ck ON app.t IS 'adopted'; \
    COMMENT ON CONSTRAINT t_own ON app.t IS 'own check'";

/// A constraint comment goes through an attach and a detach as an index's does (#2729): the
/// plan applies, the table's own check keeps its comment, and so does the one the attach takes
/// from it, which the partition no longer declares and gets back when detached. Negative:
/// another session's comment on the own check during either move is refused and rolled back.
#[test]
#[ignore = "needs PostgreSQL 18 and 16; set PBPS_TEST_PG_DB and PBPS_TEST_PG_OLD_DB"]
fn a_commented_own_check_is_kept_and_guarded_through_an_attach_and_a_detach() {
    let _ = server();
    servers(|url| {
        let own = OwnDatabase::new(url, "comments-move-check");
        let connection = own.connection();
        on_server(connection, MOVABLE_CHECKS);
        let d = adopted(connection, "comments-move-check");
        let files = Ordinary::of(&d);
        for attaching in [true, false] {
            if attaching {
                std::fs::remove_file(schema_file(&d, "app.t.yml")).unwrap();
                let parent = format!(
                    "{}\n  t:\n    from: [10]\n    to: [20]\n    checks:\n      t_own:\n        \
                     expression: (v < 100)\n        description: own check\n",
                    files.parent.trim_end()
                );
                std::fs::write(schema_file(&d, "app.p.yml"), parent).unwrap();
            } else {
                files.write(&d);
            }
            let path = connected_artifact(&d, connection, false);
            on_server(
                connection,
                "CREATE FUNCTION public.pbps_concurrent_check() RETURNS event_trigger \
                 LANGUAGE plpgsql AS $$ BEGIN \
                   EXECUTE 'COMMENT ON CONSTRAINT t_own ON app.t IS ''someone else'''; END $$; \
                 CREATE EVENT TRIGGER pbps_concurrent_check ON ddl_command_end \
                 WHEN TAG IN ('ALTER TABLE') EXECUTE FUNCTION public.pbps_concurrent_check()",
            );
            let refused = approved_apply(&d, connection, &path, &MOVE);
            on_server(
                connection,
                "DROP EVENT TRIGGER pbps_concurrent_check; \
                 DROP FUNCTION public.pbps_concurrent_check()",
            );
            assert_ne!(code(&refused), 0, "{}", said(&refused));
            assert!(
                said(&refused).contains("`t_own` has a comment other than the one this plan"),
                "{}",
                said(&refused)
            );
            assert_eq!(is_inherited(connection, "app.t"), !attaching, "rolled back");
            assert!(constraint_comment(
                connection,
                "app.t",
                "t_own",
                "own check"
            ));
            succeeds(approved_apply(&d, connection, &path, &MOVE));
            assert_eq!(is_inherited(connection, "app.t"), attaching);
            for (name, text) in [("t_own", "own check"), ("p_ck", "adopted")] {
                assert!(
                    constraint_comment(connection, "app.t", name, text),
                    "{name}"
                );
            }
            no_changes(&d, connection);
        }
        succeeds(d.run(&["verify", "--db", connection]));
    });
}

/// A table whose commented primary key an attach takes as the parent's clone, and gets back at
/// the detach (#2729). A partition's read holds no clone, so neither move is another session's
/// edit of the comment: both apply, ordinary and `--staged`, and the key keeps it. A detach
/// that declares the comment as none clears it (#3284) and one that declares its text writes
/// it; either is a statement more, so ordinary only. Negative: in a plan that moves nothing,
/// the same key's comment edited by another session is refused.
#[test]
#[ignore = "needs PostgreSQL 18 and 16; set PBPS_TEST_PG_DB and PBPS_TEST_PG_OLD_DB"]
fn a_commented_primary_key_does_not_refuse_an_attach_or_a_detach() {
    let _ = server();
    servers(|url| {
        for staged in [false, true] {
            let own = OwnDatabase::new(url, "comments-move-key");
            let connection = own.connection();
            on_server(
                connection,
                "CREATE SCHEMA app; \
                 CREATE TABLE app.p (id integer NOT NULL, CONSTRAINT p_pk PRIMARY KEY (id)) \
                   PARTITION BY RANGE (id); \
                 CREATE TABLE app.p1 PARTITION OF app.p FOR VALUES FROM (0) TO (10); \
                 CREATE TABLE app.t (id integer NOT NULL, CONSTRAINT t_pk PRIMARY KEY (id)); \
                 COMMENT ON CONSTRAINT t_pk ON app.t IS 'the key'",
            );
            let d = adopted(connection, "comments-move-key");
            let files = Ordinary::of(&d);
            assert!(
                files.table.contains("description: the key"),
                "{}",
                files.table
            );
            let apply = |name: &str| {
                succeeds(d.run(&["plan"]));
                d.commit();
                let path = d.dir.join(name);
                let mut plan = vec!["plan", "--db", connection, "--out", path.to_str().unwrap()];
                let mut extra = MOVE.to_vec();
                if staged {
                    plan.push("--staged");
                    extra.push("--staged");
                }
                succeeds(d.run(&plan));
                succeeds(approved_apply(&d, connection, &path, &extra));
            };
            let settled = || {
                assert!(constraint_comment(connection, "app.t", "t_pk", "the key"));
                no_changes(&d, connection);
            };
            let attach = |name: &str| {
                std::fs::remove_file(schema_file(&d, "app.t.yml")).unwrap();
                let parent = format!(
                    "{}\n  t:\n    from: [10]\n    to: [20]\n",
                    files.parent.trim_end()
                );
                std::fs::write(schema_file(&d, "app.p.yml"), parent).unwrap();
                apply(name);
                assert!(is_inherited(connection, "app.t"));
            };
            let detach = |name: &str, table: &str| {
                std::fs::write(schema_file(&d, "app.p.yml"), &files.parent).unwrap();
                std::fs::write(schema_file(&d, "app.t.yml"), table).unwrap();
                apply(name);
                assert!(!is_inherited(connection, "app.t"));
            };
            let line = "  description: the key\n";
            let undeclared = files.table.replace(line, "");
            assert_ne!(undeclared, files.table);
            attach("attach.json");
            settled();
            detach("detach.json", &undeclared);
            settled();
            if !staged {
                // Declared as none: the clone's text was unread, so the move is not refused
                // over it. What the plans do about the comment it returns with is not this
                // test's question.
                attach("attach-again.json");
                let none = files.table.replace(line, "  description: \"\"\n");
                detach("detach-none.json", &none);
                assert_eq!(constraint_comments(connection, "app.t"), 0);
                no_changes(&d, connection);
                // Declared, the text is one more statement after the `DETACH`, which a
                // staged plan has no room for.
                attach("attach-third.json");
                detach("detach-declared.json", &files.table);
                settled();
            }

            // Negative: a plan that moves nothing keeps the key's comment.
            std::fs::write(
                schema_file(&d, "app.t.yml"),
                read(&d, "app.t.yml") + "description: the table\n",
            )
            .unwrap();
            succeeds(d.run(&["plan"]));
            d.commit();
            let (plan, _) = plan_sql(&d, connection);
            on_server(
                connection,
                "CREATE FUNCTION public.pbps_concurrent_key() RETURNS event_trigger \
                 LANGUAGE plpgsql AS $$ BEGIN \
                   IF coalesce(current_setting('pbps.once', true), '') = '' THEN \
                     PERFORM set_config('pbps.once', '1', true); \
                     EXECUTE 'COMMENT ON CONSTRAINT t_pk ON app.t IS ''someone else'''; \
                   END IF; END $$; \
                 CREATE EVENT TRIGGER pbps_concurrent_key ON ddl_command_end \
                 WHEN TAG IN ('COMMENT') EXECUTE FUNCTION public.pbps_concurrent_key()",
            );
            let refused = approved_apply(&d, connection, &plan, &[]);
            on_server(
                connection,
                "DROP EVENT TRIGGER pbps_concurrent_key; \
                 DROP FUNCTION public.pbps_concurrent_key()",
            );
            assert_ne!(code(&refused), 0, "{}", said(&refused));
            assert!(
                said(&refused).contains("primary key has a comment other than the one this plan"),
                "{}",
                said(&refused)
            );
            assert!(constraint_comment(connection, "app.t", "t_pk", "the key"));
        }
    });
}

/// A detach turns the clones of the parent's keys, constraints and index into the table's own,
/// and keeps their comments and its columns', none of which a partition's read holds (#3284).
/// Declared as none, each is cleared by the detach's own plan, and the next one has nothing to
/// do. Negative: with no `description`, every comment stays. `--staged` has no room for the
/// statements beside the `DETACH`, so it refuses the declaring plan and applies the other.
#[test]
#[ignore = "needs PostgreSQL 18 and 16; set PBPS_TEST_PG_DB and PBPS_TEST_PG_OLD_DB"]
fn a_detach_clears_the_comments_it_declares_as_none_and_keeps_the_undeclared() {
    const HELD: &str = "SELECT \
        (SELECT count(*) FROM pg_description d JOIN pg_constraint k ON k.oid = d.objoid \
           WHERE d.classoid = 'pg_constraint'::regclass AND k.conrelid = 'app.t'::regclass) \
      + (SELECT count(*) FROM pg_description d JOIN pg_index i ON i.indexrelid = d.objoid \
           WHERE d.classoid = 'pg_class'::regclass AND i.indrelid = 'app.t'::regclass) \
      + (SELECT count(*) FROM pg_description d WHERE d.classoid = 'pg_class'::regclass \
           AND d.objoid = 'app.t'::regclass AND d.objsubid > 0)";
    let _ = server();
    servers(|url| {
        for (declared, staged) in [(true, false), (true, true), (false, false), (false, true)] {
            let own = OwnDatabase::new(url, "comments-detach-none");
            let connection = own.connection();
            on_server(
                connection,
                "CREATE SCHEMA app; \
                 CREATE TABLE app.r (id integer PRIMARY KEY); \
                 CREATE TABLE app.p (id integer NOT NULL, v integer, w integer, \
                   CONSTRAINT p_pk PRIMARY KEY (id), CONSTRAINT p_uq UNIQUE (id, v), \
                   CONSTRAINT p_ck CHECK (v > 0), \
                   CONSTRAINT p_fk FOREIGN KEY (v) REFERENCES app.r (id)) PARTITION BY RANGE (id); \
                 CREATE INDEX p_ix ON app.p (w); \
                 CREATE TABLE app.p1 PARTITION OF app.p FOR VALUES FROM (0) TO (10); \
                 CREATE TABLE app.t PARTITION OF app.p FOR VALUES FROM (10) TO (20); \
                 COMMENT ON CONSTRAINT t_pkey ON app.t IS 'key'; \
                 COMMENT ON CONSTRAINT t_id_v_key ON app.t IS 'unique'; \
                 COMMENT ON CONSTRAINT p_ck ON app.t IS 'check'; \
                 COMMENT ON CONSTRAINT p_fk ON app.t IS 'reference'; \
                 COMMENT ON INDEX app.t_w_idx IS 'index'; \
                 COMMENT ON COLUMN app.t.w IS 'column'",
            );
            let d = adopted(connection, "comments-detach-none");
            let parent = read(&d, "app.p.yml");
            let at = parent.find("\n  t:").expect("t's entry");
            let end = parent[at + 1..]
                .find("\n  p1:")
                .map_or(parent.len(), |n| at + 1 + n);
            let without = [&parent[..at], &parent[end..]].concat();
            std::fs::write(schema_file(&d, "app.p.yml"), without).unwrap();
            let check = parent
                .lines()
                .find_map(|l| l.trim().strip_prefix("p_ck: "))
                .expect("the parent's check");
            let none = |indent: &str| {
                if declared {
                    format!("{indent}description: \"\"\n")
                } else {
                    String::new()
                }
            };
            let (key, part) = (none("  "), none("    "));
            std::fs::write(
                schema_file(&d, "app.t.yml"),
                format!(
                    "table: app.t\ncolumns:\n  id:\n    type: integer\n    nullable: false\n  \
                     v:\n    type: integer\n  w:\n    type: integer\n{part}\
                     primary_key:\n  name: t_pk\n  columns: [id]\n{key}\
                     unique:\n  t_uq:\n    columns: [id, v]\n{part}\
                     checks:\n  t_ck:\n    expression: {check}\n{part}\
                     foreign_keys:\n  t_fk:\n    columns: [v]\n    references: app.r(id)\n{part}\
                     indexes:\n  t_ix:\n    columns: [w]\n{part}"
                ),
            )
            .unwrap();
            succeeds(d.run(&["plan"]));
            d.commit();
            let path = d.dir.join("detach.json");
            let mut plan = vec!["plan", "--db", connection, "--out", path.to_str().unwrap()];
            let mut extra = MOVE.to_vec();
            if staged {
                plan.push("--staged");
                extra.push("--staged");
            }
            assert_eq!(scalar(connection, HELD), 6);
            if declared && staged {
                let refused = d.run(&plan);
                assert_ne!(code(&refused), 0, "{}", said(&refused));
                assert!(
                    said(&refused).contains("--staged applies one logical change"),
                    "{}",
                    said(&refused)
                );
                continue;
            }
            succeeds(d.run(&plan));
            succeeds(approved_apply(&d, connection, &path, &extra));
            assert!(!is_inherited(connection, "app.t"));
            assert_eq!(scalar(connection, HELD), if declared { 0 } else { 6 });
            no_changes(&d, connection);
        }
    });
}

/// A constraint's comment is named by the pull's notice unless the pull wrote it (#3305). A
/// `MATCH FULL` foreign key, a check that does not inherit, a deferrable unique constraint and
/// a key of a table left out whole are not in the declarations, and neither are their comments.
/// Negatives: the held key, check, unique constraint and foreign key beside them are written
/// with theirs and named nowhere.
#[test]
#[ignore = "needs PostgreSQL 18 and 16; set PBPS_TEST_PG_DB and PBPS_TEST_PG_OLD_DB"]
fn a_comment_on_a_constraint_the_pull_leaves_out_is_named() {
    let _ = server();
    servers(|url| {
        let own = OwnDatabase::new(url, "comments-left-out");
        let connection = own.connection();
        on_server(
            connection,
            "CREATE SCHEMA app; \
             CREATE TABLE app.r (id integer PRIMARY KEY); \
             CREATE TABLE app.t (id integer, v integer, w integer, \
               CONSTRAINT held_pk PRIMARY KEY (id), \
               CONSTRAINT held_ck CHECK (v > 0), \
               CONSTRAINT held_uq UNIQUE (v), \
               CONSTRAINT late_uq UNIQUE (w) DEFERRABLE, \
               CONSTRAINT held_fk FOREIGN KEY (v) REFERENCES app.r (id), \
               CONSTRAINT own_ck CHECK (w > 0) NO INHERIT, \
               CONSTRAINT full_fk FOREIGN KEY (w) REFERENCES app.r (id) MATCH FULL); \
             CREATE TABLE app.ruled (id integer CONSTRAINT ruled_pk PRIMARY KEY); \
             CREATE RULE nothing AS ON INSERT TO app.ruled DO INSTEAD NOTHING; \
             COMMENT ON CONSTRAINT held_pk ON app.t IS 'a held key'; \
             COMMENT ON CONSTRAINT held_ck ON app.t IS 'a held check'; \
             COMMENT ON CONSTRAINT held_fk ON app.t IS 'a held reference'; \
             COMMENT ON CONSTRAINT held_uq ON app.t IS 'a held unique'; \
             COMMENT ON CONSTRAINT late_uq ON app.t IS 'left out unique'; \
             COMMENT ON CONSTRAINT own_ck ON app.t IS 'left out check'; \
             COMMENT ON CONSTRAINT full_fk ON app.t IS 'left out reference'; \
             COMMENT ON CONSTRAINT ruled_pk ON app.ruled IS 'left out table'",
        );
        // Each pull is a project of its own; the notice, and the pulled `app.t`.
        let pull = || {
            let d = Demo::new("comments-left-out");
            let pulled = said(&succeeds(d.run(&["pull", "--db", connection])));
            let notice = pulled
                .lines()
                .find(|l| l.contains("comment(s) on table constraint:"))
                .unwrap_or_else(|| panic!("no constraint comment notice:\n{pulled}"))
                .to_owned();
            (notice, read(&d, "app.t.yml"))
        };
        // Four are left out; the notice shows three by name and counts the rest, so the
        // table left out whole is asked about in a second pull.
        let (notice, _) = pull();
        assert!(notice.contains("4 comment(s)"), "{notice}");
        on_server(connection, "COMMENT ON CONSTRAINT own_ck ON app.t IS NULL");
        let (notice, table) = pull();
        assert!(notice.contains("3 comment(s)"), "{notice}");
        for named in [
            "`full_fk on app.t`",
            "`late_uq on app.t`",
            "`ruled_pk on app.ruled`",
        ] {
            assert!(notice.contains(named), "{named}: {notice}");
        }
        on_server(
            connection,
            "COMMENT ON CONSTRAINT own_ck ON app.t IS 'left out check'; \
             COMMENT ON CONSTRAINT ruled_pk ON app.ruled IS NULL",
        );
        let (notice, _) = pull();
        assert!(
            notice.contains("3 comment(s)") && notice.contains("`own_ck on app.t`"),
            "{notice}"
        );
        assert!(!notice.contains("held_"), "{notice}");
        for text in [
            "a held key",
            "a held check",
            "a held unique",
            "a held reference",
        ] {
            assert!(table.contains(text), "{text}:\n{table}");
        }
        assert!(!table.contains("left out"), "{table}");
    });
}

/// How many comments the catalog holds on the type `name` and on its constraints.
fn type_comments_on(connection: &str, name: &str) -> i64 {
    scalar(
        connection,
        &format!(
            "SELECT count(*) FROM pg_description WHERE (classoid = 'pg_type'::regclass \
             AND objoid = '{name}'::regtype) OR (classoid = 'pg_constraint'::regclass AND objoid IN \
             (SELECT oid FROM pg_constraint WHERE contypid = '{name}'::regtype))"
        ),
    )
}

/// Whether the type `name` carries exactly `text`.
fn type_comment(connection: &str, name: &str, text: &str) -> bool {
    scalar(
        connection,
        &format!(
            "SELECT count(*) FROM pg_description WHERE classoid = 'pg_type'::regclass \
             AND objoid = '{name}'::regtype AND description = '{text}'"
        ),
    ) == 1
}

/// Whether the check `check` of the domain `name` carries exactly `text`.
fn check_comment(connection: &str, name: &str, check: &str, text: &str) -> bool {
    scalar(
        connection,
        &format!(
            "SELECT count(*) FROM pg_description d JOIN pg_constraint k ON k.oid = d.objoid \
             WHERE d.classoid = 'pg_constraint'::regclass AND k.contypid = '{name}'::regtype \
             AND k.conname = '{check}' AND d.description = '{text}'"
        ),
    ) == 1
}

/// An enum, a domain with three checks (one whose name and comment need quoting, one with
/// no comment), a type with none, and a table over two of them.
const TYPES: &str = "CREATE SCHEMA app; \
    CREATE TYPE app.mood AS ENUM ('sad', 'ok', 'happy'); \
    COMMENT ON TYPE app.mood IS 'how it feels'; \
    CREATE TYPE app.bare AS ENUM ('a'); \
    CREATE DOMAIN app.qty AS integer CONSTRAINT qty_pos CHECK (VALUE > 0) \
        CONSTRAINT qty_max CHECK (VALUE < 100) \
        CONSTRAINT \"Odd \"\"ck\"\"\" CHECK (VALUE <> 13); \
    COMMENT ON DOMAIN app.qty IS 'a quantity'; \
    COMMENT ON CONSTRAINT qty_pos ON DOMAIN app.qty IS 'positive'; \
    COMMENT ON CONSTRAINT \"Odd \"\"ck\"\"\" ON DOMAIN app.qty IS E'it''s %s \\\\ odd'; \
    CREATE TABLE app.t (id integer PRIMARY KEY, m app.mood, q app.qty)";

const ODD_CHECK: &str = r#"Odd "ck""#;
const ODD_CHECK_TEXT: &str = r"it''s %s \ odd";

fn assert_types_comments(connection: &str) {
    assert!(type_comment(connection, "app.mood", "how it feels"));
    assert!(type_comment(connection, "app.qty", "a quantity"));
    assert!(check_comment(connection, "app.qty", "qty_pos", "positive"));
    assert!(check_comment(
        connection,
        "app.qty",
        ODD_CHECK,
        ODD_CHECK_TEXT
    ));
    assert_eq!(type_comments_on(connection, "app.qty"), 3);
    assert_eq!(type_comments_on(connection, "app.bare"), 0);
}

/// Pulled, a database with comments on enums, domains and domain checks plans nothing and
/// rebuilds the same comments (#2729). Negatives: a type and a check with no comment have no
/// `description`, and the pull names none of the held ones as unheld.
#[test]
#[ignore = "needs PostgreSQL 18 and 16; set PBPS_TEST_PG_DB and PBPS_TEST_PG_OLD_DB"]
fn a_pulled_projects_type_comments_are_in_sync_and_rebuild_the_same() {
    let _ = server();
    servers(|url| {
        let own = OwnDatabase::new(url, "comments-type-trip");
        let connection = own.connection();
        on_server(connection, TYPES);
        let d = Demo::new("comments-type-trip");
        let pulled = said(&succeeds(d.run(&["pull", "--db", connection])));
        assert!(!pulled.contains("comment(s) on"), "{pulled}");
        d.commit();
        succeeds(d.run(&["baseline", "--db", connection, "--reason", "adopt"]));
        let files = ["app.mood.type.yml", "app.qty.type.yml", "app.bare.type.yml"];
        let mood = read(&d, files[0]);
        assert!(mood.contains("description: how it feels"), "{mood}");
        let qty = read(&d, files[1]);
        assert!(qty.contains("description: a quantity"), "{qty}");
        assert!(qty.contains("description: positive"), "{qty}");
        assert_eq!(qty.matches("description:").count(), 3, "{qty}");
        assert!(!read(&d, files[2]).contains("description"));
        succeeds(d.run(&["fmt", "--check"]));
        let plan = no_changes(&d, connection);
        assert!(!plan.contains("not declared"), "{plan}");
        succeeds(d.run(&["verify", "--db", connection]));

        let target = OwnDatabase::new(url, "comments-type-rebuilt");
        let db = target.connection();
        on_server(db, "CREATE SCHEMA app");
        succeeds(d.run(&["baseline", "--db", db, "--reason", "empty database"]));
        let plan_file = artifact(&d, db);
        succeeds(approved_apply(&d, db, &plan_file, &[]));
        assert_types_comments(db);
        no_changes(&d, db);
        let again = Demo::new("comments-type-trip-again");
        succeeds(again.run(&["pull", "--db", db]));
        for file in files {
            assert_eq!(read(&again, file), read(&d, file), "{file}");
        }
    });
}

/// Applies one edit of the declaration `file` and returns the plan's SQL; the next plan is
/// empty.
fn edit_type(d: &Demo, connection: &str, file: &str, from: &str, to: &str) -> String {
    let text = read(d, file);
    assert!(text.contains(from), "`{from}` is not in:\n{text}");
    std::fs::write(schema_file(d, file), text.replacen(from, to, 1)).unwrap();
    d.commit();
    apply_edit(d, connection, false)
}

/// Plans what the committed project asks of `connection`, applies it, and finds nothing left.
fn apply_edit(d: &Demo, connection: &str, staged: bool) -> String {
    let plan = d.dir.join("plan.json");
    let sql = d.dir.join("plan.sql");
    let mut args = vec![
        "plan",
        "--db",
        connection,
        "--out",
        plan.to_str().unwrap(),
        "--sql",
        sql.to_str().unwrap(),
    ];
    let mut allow = vec![
        "--allow",
        "destructive,rename,constraint,narrowing,revoke,type-rebuild",
    ];
    if staged {
        args.push("--staged");
        allow.push("--staged");
    }
    succeeds(d.run(&args));
    succeeds(approved_apply(d, connection, &plan, &allow));
    no_changes(d, connection);
    std::fs::read_to_string(&sql).unwrap()
}

/// A type's and a domain check's comment is set, changed and cleared by one statement each;
/// one nothing declares survives an apply and an added enum value, and is counted; a rename
/// keeps a comment; a check added again with another expression gets its declared one back
/// (#2729).
#[test]
#[ignore = "needs PostgreSQL 18 and 16; set PBPS_TEST_PG_DB and PBPS_TEST_PG_OLD_DB"]
fn type_comments_are_set_changed_cleared_and_kept() {
    let _ = server();
    servers(|url| {
        let own = OwnDatabase::new(url, "comments-type-edits");
        let connection = own.connection();
        on_server(connection, TYPES);
        let d = adopted(connection, "comments-type-edits");
        let (mood, qty, bare) = ("app.mood.type.yml", "app.qty.type.yml", "app.bare.type.yml");
        let one = |sql: &str, statement: &str| {
            assert_eq!(sql.matches("COMMENT ON").count(), 1, "{sql}");
            assert!(sql.contains(statement), "`{statement}` is not in:\n{sql}");
        };

        let sql = edit_type(&d, connection, mood, "how it feels", "how they feel");
        one(
            &sql,
            "COMMENT ON TYPE \"app\".\"mood\" IS E'how they feel';",
        );
        let sql = edit_type(&d, connection, qty, "positive", "above zero");
        one(
            &sql,
            "COMMENT ON CONSTRAINT \"qty_pos\" ON DOMAIN \"app\".\"qty\" IS E'above zero';",
        );
        assert!(check_comment(
            connection,
            "app.qty",
            "qty_pos",
            "above zero"
        ));
        let sql = edit_type(
            &d,
            connection,
            qty,
            "description: a quantity",
            "description: \"\"",
        );
        one(&sql, "COMMENT ON TYPE \"app\".\"qty\" IS NULL;");
        assert_eq!(type_comments_on(connection, "app.qty"), 2);
        let sql = edit_type(
            &d,
            connection,
            bare,
            "values:",
            "description: now said\nvalues:",
        );
        one(&sql, "COMMENT ON TYPE \"app\".\"bare\" IS E'now said';");

        // A check dropped and added with another expression: its comment is written after.
        let sql = edit_type(&d, connection, qty, "VALUE > 0", "VALUE > 1");
        one(&sql, "COMMENT ON CONSTRAINT \"qty_pos\" ON DOMAIN");
        let added = sql.find("ADD CONSTRAINT \"qty_pos\"").expect("added again");
        assert!(added < sql.find("COMMENT ON").unwrap(), "{sql}");
        assert!(check_comment(
            connection,
            "app.qty",
            "qty_pos",
            "above zero"
        ));
        assert!(check_comment(
            connection,
            "app.qty",
            ODD_CHECK,
            ODD_CHECK_TEXT
        ));

        // Undeclared: left, counted, not drift, and kept by an added value.
        let text = read(&d, mood).replace("description: how they feel\n", "");
        std::fs::write(schema_file(&d, mood), text).unwrap();
        d.commit();
        on_server(connection, "COMMENT ON TYPE app.mood IS 'ops note'");
        let said_plan = no_changes(&d, connection);
        assert!(
            said_plan.contains("1 comment in the database is not declared"),
            "{said_plan}"
        );
        succeeds(d.run(&["verify", "--db", connection]));
        let sql = edit_type(&d, connection, mood, "happy]", "happy, great]");
        assert!(
            sql.contains("ADD VALUE") && !sql.contains("COMMENT ON"),
            "{sql}"
        );
        assert!(type_comment(connection, "app.mood", "ops note"));

        // A rename keeps the comment and plans none.
        let text = read(&d, bare).replace(
            "enum: app.bare",
            "enum: app.plain_enum\nrenamed_from: app.bare",
        );
        std::fs::write(schema_file(&d, bare), text).unwrap();
        succeeds(d.run(&["plan", "--no-dev"]));
        d.commit();
        let sql = apply_edit(&d, connection, false);
        assert!(
            sql.contains("RENAME TO") && !sql.contains("COMMENT ON"),
            "{sql}"
        );
        assert!(type_comment(connection, "app.plain_enum", "now said"));

        // Renamed, a type's undeclared comments are still counted: an enum's own and a
        // domain check's.
        on_server(
            connection,
            "COMMENT ON CONSTRAINT qty_max ON DOMAIN app.qty IS 'ops check'",
        );
        for (file, from, to) in [
            (
                mood,
                "enum: app.mood",
                "enum: app.feeling\nrenamed_from: app.mood",
            ),
            (
                qty,
                "domain: app.qty",
                "domain: app.amount\nrenamed_from: app.qty",
            ),
        ] {
            let text = read(&d, file);
            assert!(text.contains(from), "`{from}` is not in:\n{text}");
            std::fs::write(schema_file(&d, file), text.replacen(from, to, 1)).unwrap();
        }
        succeeds(d.run(&["plan", "--no-dev"]));
        d.commit();
        let renaming = said(&succeeds(d.run(&["plan", "--db", connection])));
        assert!(
            renaming.contains("2 comments in the database are not declared"),
            "{renaming}"
        );
    });
}

/// A rebuilt enum or domain is a new object under the old name, and carries its declared
/// comment and domain check comments; `""` leaves none, and an undeclared type comment is
/// carried by the swap. A staged rebuild of a described type is still one change (#2729,
/// DEC-2729.4).
#[test]
#[ignore = "needs PostgreSQL 18 and 16; set PBPS_TEST_PG_DB and PBPS_TEST_PG_OLD_DB"]
fn a_rebuilt_type_keeps_its_declared_comments() {
    let _ = server();
    servers(|url| {
        let own = OwnDatabase::new(url, "comments-type-rebuild");
        let connection = own.connection();
        on_server(connection, TYPES);
        on_server(
            connection,
            "INSERT INTO app.t VALUES (1, 'ok', 5); \
             CREATE TYPE app.kept AS ENUM ('x', 'y'); COMMENT ON TYPE app.kept IS 'ops note'; \
             CREATE TYPE app.cleared AS ENUM ('x', 'y'); COMMENT ON TYPE app.cleared IS 'old'",
        );
        let d = adopted(connection, "comments-type-rebuild");
        let (mood, qty) = ("app.mood.type.yml", "app.qty.type.yml");
        let write = |file: &str, from: &str, to: &str| {
            let text = read(&d, file);
            assert!(text.contains(from), "`{from}` is not in:\n{text}");
            std::fs::write(schema_file(&d, file), text.replacen(from, to, 1)).unwrap();
        };
        write(mood, "[sad, ", "[");
        write(qty, "type: integer", "type: bigint");
        write("app.kept.type.yml", "description: ops note\n", "");
        write("app.kept.type.yml", ", \"y\"]", "]");
        write(
            "app.cleared.type.yml",
            "description: old",
            "description: \"\"",
        );
        write("app.cleared.type.yml", ", \"y\"]", "]");
        d.commit();
        let sql = apply_edit(&d, connection, false);
        assert!(sql.contains("pbps_rebuild_"), "{sql}");
        assert!(type_comment(connection, "app.mood", "how it feels"));
        assert!(type_comment(connection, "app.qty", "a quantity"));
        assert!(check_comment(connection, "app.qty", "qty_pos", "positive"));
        assert!(check_comment(
            connection,
            "app.qty",
            ODD_CHECK,
            ODD_CHECK_TEXT
        ));
        assert_eq!(type_comments_on(connection, "app.qty"), 3);
        assert!(type_comment(connection, "app.kept", "ops note"));
        assert_eq!(type_comments_on(connection, "app.cleared"), 0);
        assert_eq!(scalar(connection, "SELECT count(*) FROM app.t"), 1);

        write(mood, ", happy]", "]");
        d.commit();
        let sql = apply_edit(&d, connection, true);
        assert!(sql.contains("COMMENT ON TYPE \"app\".\"mood\""), "{sql}");
        assert!(type_comment(connection, "app.mood", "how it feels"));
    });
}

/// The close holds a type's comment the plan set, and a domain check's that it did not: an
/// event trigger stands in for another session editing one as the apply writes its own
/// (#2729).
#[test]
#[ignore = "needs PostgreSQL 18 and 16; set PBPS_TEST_PG_DB and PBPS_TEST_PG_OLD_DB"]
fn another_sessions_edit_of_a_type_comment_is_refused() {
    let _ = server();
    servers(|url| {
        for (name, other, said_of) in [
            (
                "comments-type-guard-set",
                "COMMENT ON TYPE app.mood IS ''someone else''",
                "type `app.mood`",
            ),
            (
                "comments-type-guard-kept",
                "COMMENT ON CONSTRAINT qty_pos ON DOMAIN app.qty IS ''someone else''",
                "check `qty_pos`",
            ),
        ] {
            let own = OwnDatabase::new(url, name);
            let connection = own.connection();
            on_server(connection, TYPES);
            let d = adopted(connection, name);
            let file = "app.mood.type.yml";
            let text = read(&d, file).replace("how it feels", "planned text");
            std::fs::write(schema_file(&d, file), text).unwrap();
            d.commit();
            let (plan, _) = plan_sql(&d, connection);
            on_server(
                connection,
                &format!(
                    "CREATE FUNCTION public.pbps_concurrent_comment() RETURNS event_trigger \
                     LANGUAGE plpgsql AS $$ BEGIN \
                     IF coalesce(current_setting('pbps.once', true), '') = '' THEN \
                       PERFORM set_config('pbps.once', '1', true); \
                       EXECUTE '{}'; END IF; END $$; \
                     CREATE EVENT TRIGGER pbps_concurrent_comment ON ddl_command_end \
                     WHEN TAG IN ('COMMENT') EXECUTE FUNCTION public.pbps_concurrent_comment()",
                    other
                ),
            );
            let refused = approved_apply(&d, connection, &plan, &[]);
            on_server(
                connection,
                "DROP EVENT TRIGGER pbps_concurrent_comment; \
                 DROP FUNCTION public.pbps_concurrent_comment()",
            );
            assert_ne!(code(&refused), 0, "{}", said(&refused));
            assert!(said(&refused).contains(said_of), "{}", said(&refused));
        }
    });
}

/// A rebuild's swap writes the undeclared comment back, and the close of a staged apply holds
/// it to that text: an event trigger stands in for another session clearing it as the swap
/// writes it, between two reads that then both find none. Negative: the same staged rebuild
/// with no trigger applies and keeps the comment (#2729).
#[test]
#[ignore = "needs PostgreSQL 18 and 16; set PBPS_TEST_PG_DB and PBPS_TEST_PG_OLD_DB"]
fn a_comment_a_staged_rebuild_should_carry_back_is_held_at_the_close() {
    let _ = server();
    servers(|url| {
        let own = OwnDatabase::new(url, "comments-type-carried");
        let connection = own.connection();
        on_server(
            connection,
            "CREATE SCHEMA app; CREATE TYPE app.kept AS ENUM ('x', 'y', 'z'); \
             COMMENT ON TYPE app.kept IS 'ops note'",
        );
        let d = adopted(connection, "comments-type-carried");
        let file = "app.kept.type.yml";
        let write = |from: &str, to: &str| {
            let text = read(&d, file);
            assert!(text.contains(from), "`{from}` is not in:\n{text}");
            std::fs::write(schema_file(&d, file), text.replacen(from, to, 1)).unwrap();
            d.commit();
        };
        write("description: ops note\n", "");
        write(", z]", "]");
        let sql = apply_edit(&d, connection, true);
        assert!(sql.contains("pbps_rebuild_"), "{sql}");
        assert!(type_comment(connection, "app.kept", "ops note"));

        write(", \"y\"]", "]");
        let plan = d.dir.join("carried.json");
        succeeds(d.run(&[
            "plan",
            "--db",
            connection,
            "--staged",
            "--out",
            plan.to_str().unwrap(),
        ]));
        // Only the replacement's comment: the old type keeps its own until it is dropped.
        let old = scalar(connection, "SELECT 'app.kept'::regtype::oid::bigint");
        on_server(
            connection,
            &format!(
                "CREATE FUNCTION public.pbps_concurrent_clear() RETURNS event_trigger \
                 LANGUAGE plpgsql AS $$ DECLARE t oid := to_regtype('app.kept'); BEGIN \
                 IF t <> {old} AND obj_description(t, 'pg_type') IS NOT NULL THEN \
                   COMMENT ON TYPE app.kept IS NULL; END IF; END $$; \
                 CREATE EVENT TRIGGER pbps_concurrent_clear ON ddl_command_end \
                 WHEN TAG IN ('COMMENT') EXECUTE FUNCTION public.pbps_concurrent_clear()"
            ),
        );
        let refused = approved_apply(
            &d,
            connection,
            &plan,
            &[
                "--allow",
                "destructive,rename,constraint,narrowing,revoke,type-rebuild",
                "--staged",
            ],
        );
        on_server(
            connection,
            "DROP EVENT TRIGGER pbps_concurrent_clear; \
             DROP FUNCTION public.pbps_concurrent_clear()",
        );
        // The trigger did clear it: what the apply left is not what the plan leaves.
        assert_eq!(type_comments_on(connection, "app.kept"), 0);
        assert_ne!(code(&refused), 0, "{}", said(&refused));
        assert!(
            said(&refused).contains("type `app.kept` has a comment other than"),
            "{}",
            said(&refused)
        );
    });
}

/// A staged domain rebuild is read at each statement where its type stands then: the
/// replacement is made under a temporary name, and the swap renames it, which makes none of its
/// checks. An event trigger stands in for another session commenting a check of the replacement
/// as the swap renames it; the checkpoint after the rename holds a comment the one before did
/// not (#2729, DEC-2729.4). Negative: the same staged rebuild with no trigger applies.
#[test]
#[ignore = "needs PostgreSQL 18 and 16; set PBPS_TEST_PG_DB and PBPS_TEST_PG_OLD_DB"]
fn a_comment_set_on_a_staged_replacement_before_its_rename_is_refused() {
    let _ = server();
    servers(|url| {
        let own = OwnDatabase::new(url, "comments-staged-replacement");
        let connection = own.connection();
        on_server(
            connection,
            "CREATE SCHEMA app; \
             CREATE DOMAIN app.pos AS integer CONSTRAINT pos_ck CHECK (VALUE > 0)",
        );
        let d = adopted(connection, "comments-staged-replacement");
        let file = "app.pos.type.yml";
        let write = |from: &str, to: &str| {
            let text = read(&d, file);
            assert!(text.contains(from), "`{from}` is not in:\n{text}");
            std::fs::write(schema_file(&d, file), text.replacen(from, to, 1)).unwrap();
            d.commit();
        };
        let staged = |plan: &std::path::Path| {
            succeeds(d.run(&[
                "plan",
                "--db",
                connection,
                "--staged",
                "--out",
                plan.to_str().unwrap(),
            ]));
            approved_apply(
                &d,
                connection,
                plan,
                &[
                    "--allow",
                    "destructive,rename,constraint,narrowing,revoke,type-rebuild",
                    "--staged",
                ],
            )
        };
        write("type: integer", "type: bigint");
        let plan = d.dir.join("without.json");
        succeeds(staged(&plan));
        no_changes(&d, connection);
        assert_eq!(type_comments_on(connection, "app.pos"), 0);

        write("type: bigint", "type: integer");
        on_server(
            connection,
            "CREATE FUNCTION public.pbps_comment_replacement() RETURNS event_trigger \
             LANGUAGE plpgsql AS $$ DECLARE r text; BEGIN \
             SELECT typname INTO r FROM pg_type WHERE typtype = 'd' \
               AND typnamespace = 'app'::regnamespace AND typname LIKE 'pbps_rebuild_%'; \
             IF r IS NOT NULL AND to_regtype('app.pos') IS NULL THEN \
               EXECUTE format('COMMENT ON CONSTRAINT pos_ck ON DOMAIN app.%I IS %L', r, 'other'); \
             END IF; END $$; \
             CREATE EVENT TRIGGER pbps_comment_replacement ON ddl_command_start \
             WHEN TAG IN ('ALTER DOMAIN') EXECUTE FUNCTION public.pbps_comment_replacement()",
        );
        let plan = d.dir.join("with.json");
        let refused = staged(&plan);
        on_server(
            connection,
            "DROP EVENT TRIGGER pbps_comment_replacement; \
             DROP FUNCTION public.pbps_comment_replacement()",
        );
        // The trigger did comment the check the rename kept.
        assert!(check_comment(connection, "app.pos", "pos_ck", "other"));
        assert_ne!(code(&refused), 0, "{}", said(&refused));
        assert!(
            said(&refused).contains("type `app.pos` check `pos_ck` has a comment other than"),
            "{}",
            said(&refused)
        );
    });
}

const STAGED_ALLOW: [&str; 3] = [
    "--allow",
    "destructive,rename,constraint,narrowing,revoke,type-rebuild",
    "--staged",
];

/// Plans `--staged` with `trigger` armed (it stops the run where it fires), applies, and
/// removes the trigger: what the stopped apply printed.
fn stopped_staged(d: &Demo, connection: &str, plan: &std::path::Path, trigger: &str) -> String {
    on_server(connection, trigger);
    succeeds(d.run(&[
        "plan",
        "--db",
        connection,
        "--staged",
        "--out",
        plan.to_str().unwrap(),
    ]));
    let stopped = approved_apply(d, connection, plan, &STAGED_ALLOW);
    on_server(
        connection,
        "DROP EVENT TRIGGER IF EXISTS pbps_stop; DROP FUNCTION IF EXISTS public.pbps_stop()",
    );
    format!("{}{}", stdout(&stopped), stderr(&stopped))
}

/// The same plan, resumed: a staged apply stopped between two statements holds what it finds
/// to what the persisted checkpoint recorded, a comment included, which the checksum leaves
/// out, and under the checkpoint's own addresses (#2729, DEC-3377.1).
fn resumed(d: &Demo, connection: &str, plan: &std::path::Path) -> std::process::Output {
    let mut args = STAGED_ALLOW.to_vec();
    args.push("--resume");
    approved_apply(d, connection, plan, &args)
}

/// A comment on an untouched managed domain check changes while a staged apply is stopped after
/// its last statement: the closing-only resume refuses it, naming the check, where a resume
/// that compared a fresh read with itself recorded it. Negative: the same resume with the
/// comment as it was applies.
#[test]
#[ignore = "needs PostgreSQL 18 and 16; set PBPS_TEST_PG_DB and PBPS_TEST_PG_OLD_DB"]
fn a_closing_only_resume_holds_a_domain_check_comment_to_the_checkpoint() {
    let _ = server();
    servers(|url| {
        let own = OwnDatabase::new(url, "comments-resume-closing");
        let connection = own.connection();
        on_server(
            connection,
            "CREATE SCHEMA app; CREATE TABLE app.t (id integer); \
             CREATE DOMAIN app.pos AS integer CONSTRAINT pos_ck CHECK (VALUE > 0); \
             COMMENT ON CONSTRAINT pos_ck ON DOMAIN app.pos IS 'ops'",
        );
        let d = adopted(connection, "comments-resume-closing");
        let text = read(&d, "app.t.yml");
        std::fs::write(
            schema_file(&d, "app.t.yml"),
            text.replacen("columns:\n", "columns:\n  extra:\n    type: text\n", 1),
        )
        .unwrap();
        succeeds(d.run(&["plan", "--no-dev"]));
        d.commit();
        // Someone comments the table as the last statement runs: the apply stops there.
        let plan = d.dir.join("closing.json");
        let stopped = stopped_staged(
            &d,
            connection,
            &plan,
            "CREATE FUNCTION public.pbps_stop() RETURNS event_trigger LANGUAGE plpgsql AS $$ \
             BEGIN COMMENT ON TABLE app.t IS 'by someone'; END $$; \
             CREATE EVENT TRIGGER pbps_stop ON ddl_command_end WHEN TAG IN ('ALTER TABLE') \
             EXECUTE FUNCTION public.pbps_stop()",
        );
        assert!(stopped.contains("statement 1 of 1 done"), "{stopped}");
        let check = |text: &str| {
            on_server(
                connection,
                &format!("COMMENT ON CONSTRAINT pos_ck ON DOMAIN app.pos IS '{text}'"),
            )
        };
        check("edited while stopped");
        let refused = resumed(&d, connection, &plan);
        assert_ne!(code(&refused), 0, "{}", said(&refused));
        assert!(
            said(&refused).contains("type `app.pos` check `pos_ck`"),
            "{}",
            said(&refused)
        );
        check("ops");
        succeeds(resumed(&d, connection, &plan));
        assert!(check_comment(connection, "app.pos", "pos_ck", "ops"));
    });
}

/// A staged domain rebuild stopped after its replacement is made, before the dependent column
/// is retyped: the checkpoint records the replacement at its temporary name, and the resume
/// compares its check comment there. Negative: the same resume with no comment applies.
#[test]
#[ignore = "needs PostgreSQL 18 and 16; set PBPS_TEST_PG_DB and PBPS_TEST_PG_OLD_DB"]
fn a_resume_between_a_replacement_and_its_rename_reads_it_at_its_temporary_name() {
    let _ = server();
    servers(|url| {
        let own = OwnDatabase::new(url, "comments-resume-replacement");
        let connection = own.connection();
        on_server(
            connection,
            "CREATE SCHEMA app; \
             CREATE DOMAIN app.pos AS integer CONSTRAINT pos_ck CHECK (VALUE > 0); \
             CREATE TABLE app.t (id integer, v app.pos)",
        );
        let d = adopted(connection, "comments-resume-replacement");
        let text = read(&d, "app.pos.type.yml");
        assert!(text.contains("type: integer"), "{text}");
        std::fs::write(
            schema_file(&d, "app.pos.type.yml"),
            text.replacen("type: integer", "type: bigint", 1),
        )
        .unwrap();
        d.commit();
        // The old domain's drop is the third statement, and it fails: the column holds the
        // replacement by then, which still stands at its temporary name.
        let plan = d.dir.join("replacement.json");
        let stopped = stopped_staged(
            &d,
            connection,
            &plan,
            "CREATE FUNCTION public.pbps_stop() RETURNS event_trigger LANGUAGE plpgsql AS $$ \
             BEGIN IF (SELECT atttypid::regtype::text FROM pg_attribute \
               WHERE attrelid = 'app.t'::regclass AND attname = 'v') LIKE '%pbps_rebuild_%' THEN \
               RAISE EXCEPTION 'stopped'; END IF; END $$; \
             CREATE EVENT TRIGGER pbps_stop ON ddl_command_start WHEN TAG IN ('DROP DOMAIN') \
             EXECUTE FUNCTION public.pbps_stop()",
        );
        assert!(stopped.contains("stopped"), "{stopped}");
        let tmp = text_of(
            connection,
            "SELECT typname FROM pg_type WHERE typtype = 'd' AND typname LIKE 'pbps_rebuild_%'",
        );
        let comment = |text: &str| {
            on_server(
                connection,
                &format!("COMMENT ON CONSTRAINT pos_ck ON DOMAIN app.{tmp} IS {text}"),
            )
        };
        comment("'edited while stopped'");
        let refused = resumed(&d, connection, &plan);
        assert_ne!(code(&refused), 0, "{}", said(&refused));
        assert!(
            said(&refused).contains(&format!("type `app.{tmp}` check `pos_ck`")),
            "{}",
            said(&refused)
        );
        comment("NULL");
        succeeds(resumed(&d, connection, &plan));
        no_changes(&d, connection);
    });
}

/// The same stopped rebuild, with the check's comment declared: while it is stopped, before the
/// plan has written that comment, someone sets it by hand to the text the plan is to write. The
/// resume is no statement of the plan, so it takes nothing but the checkpoint's own comment and
/// refuses. Negative: the resume with the checkpoint's comment applies and writes the plan's.
#[test]
#[ignore = "needs PostgreSQL 18 and 16; set PBPS_TEST_PG_DB and PBPS_TEST_PG_OLD_DB"]
fn a_resume_refuses_a_check_comment_set_by_hand_to_the_text_the_plan_will_write() {
    let _ = server();
    servers(|url| {
        let own = OwnDatabase::new(url, "comments-resume-planned-text");
        let connection = own.connection();
        on_server(
            connection,
            "CREATE SCHEMA app; \
             CREATE DOMAIN app.pos AS integer CONSTRAINT pos_ck CHECK (VALUE > 0); \
             COMMENT ON CONSTRAINT pos_ck ON DOMAIN app.pos IS 'old'; \
             CREATE TABLE app.t (id integer, v app.pos)",
        );
        let d = adopted(connection, "comments-resume-planned-text");
        let text = read(&d, "app.pos.type.yml");
        assert!(text.contains("description: old"), "{text}");
        std::fs::write(
            schema_file(&d, "app.pos.type.yml"),
            text.replacen("type: integer", "type: bigint", 1).replacen(
                "description: old",
                "description: planned",
                1,
            ),
        )
        .unwrap();
        d.commit();
        let plan = d.dir.join("planned-text.json");
        let stopped = stopped_staged(
            &d,
            connection,
            &plan,
            "CREATE FUNCTION public.pbps_stop() RETURNS event_trigger LANGUAGE plpgsql AS $$ \
             BEGIN IF (SELECT atttypid::regtype::text FROM pg_attribute \
               WHERE attrelid = 'app.t'::regclass AND attname = 'v') LIKE '%pbps_rebuild_%' THEN \
               RAISE EXCEPTION 'stopped'; END IF; END $$; \
             CREATE EVENT TRIGGER pbps_stop ON ddl_command_start WHEN TAG IN ('DROP DOMAIN') \
             EXECUTE FUNCTION public.pbps_stop()",
        );
        assert!(stopped.contains("stopped"), "{stopped}");
        let tmp = text_of(
            connection,
            "SELECT typname FROM pg_type WHERE typtype = 'd' AND typname LIKE 'pbps_rebuild_%'",
        );
        let comment = |text: &str| {
            on_server(
                connection,
                &format!("COMMENT ON CONSTRAINT pos_ck ON DOMAIN app.{tmp} IS {text}"),
            )
        };
        let held = scalar_check_comment(connection, &tmp);
        let completed = latest_snapshot(connection).staged.unwrap().completed;
        comment("'planned'");
        let refused = resumed(&d, connection, &plan);
        assert_ne!(code(&refused), 0, "{}", said(&refused));
        assert_eq!(
            latest_snapshot(connection).staged.unwrap().completed,
            completed
        );
        assert!(
            said(&refused).contains(&format!("type `app.{tmp}` check `pos_ck`")),
            "{}",
            said(&refused)
        );
        comment(&held);
        succeeds(resumed(&d, connection, &plan));
        assert!(check_comment(connection, "app.pos", "pos_ck", "planned"));
        no_changes(&d, connection);
    });
}

/// A staged enum rebuild paused after its replacement is made, before the column is retyped:
/// the checkpoint records the replacement at its temporary name, so a comment changed on it
/// while paused is a difference from the checkpoint, and the resume is refused before a
/// statement runs. Negative: with the comment as it was, the resume applies.
#[test]
#[ignore = "needs PostgreSQL 18 and 16; set PBPS_TEST_PG_DB and PBPS_TEST_PG_OLD_DB"]
fn a_comment_changed_on_a_staged_enum_replacement_while_paused_refuses_the_resume() {
    let _ = server();
    servers(|url| {
        let own = OwnDatabase::new(url, "comments-resume-enum");
        let connection = own.connection();
        on_server(
            connection,
            "CREATE SCHEMA app; CREATE TYPE app.mood AS ENUM ('sad', 'ok', 'happy'); \
             CREATE TABLE app.t (id integer, m app.mood)",
        );
        let d = adopted(connection, "comments-resume-enum");
        let text = read(&d, "app.mood.type.yml");
        assert!(text.contains("happy"), "{text}");
        std::fs::write(
            schema_file(&d, "app.mood.type.yml"),
            text.replacen(", happy", "", 1),
        )
        .unwrap();
        d.commit();
        // The column's retype is the second statement, and it fails: the replacement is there.
        let plan = d.dir.join("enum.json");
        let stopped = stopped_staged(
            &d,
            connection,
            &plan,
            "CREATE FUNCTION public.pbps_stop() RETURNS event_trigger LANGUAGE plpgsql AS $$ \
             BEGIN RAISE EXCEPTION 'stopped'; END $$; \
             CREATE EVENT TRIGGER pbps_stop ON ddl_command_start WHEN TAG IN ('ALTER TABLE') \
             EXECUTE FUNCTION public.pbps_stop()",
        );
        assert!(stopped.contains("statement 1 of"), "{stopped}");
        let tmp = text_of(
            connection,
            "SELECT typname FROM pg_type WHERE typtype = 'e' AND typname LIKE 'pbps_rebuild_%'",
        );
        let completed = latest_snapshot(connection).staged.unwrap().completed;
        assert_eq!(completed, 1);
        on_server(
            connection,
            &format!("COMMENT ON TYPE app.{tmp} IS 'edited while stopped'"),
        );
        let refused = resumed(&d, connection, &plan);
        assert_ne!(code(&refused), 0, "{}", said(&refused));
        assert!(
            said(&refused).contains(&format!("type `app.{tmp}` comment")),
            "{}",
            said(&refused)
        );
        assert_eq!(
            latest_snapshot(connection).staged.unwrap().completed,
            completed
        );
        on_server(connection, &format!("COMMENT ON TYPE app.{tmp} IS NULL"));
        succeeds(resumed(&d, connection, &plan));
        no_changes(&d, connection);
    });
}

/// The type a staged rebuild replaces still stands under its own name until the swap's drop,
/// and the resume holds it to what was approved beside its replacement: a label added to the
/// source enum, or a check to the source domain, while the apply is paused before the column
/// is retyped is refused before a statement runs and the completed count stays. Negative: with
/// no edit the resume applies (DEC-3377.1).
#[test]
#[ignore = "needs PostgreSQL 18 and 16; set PBPS_TEST_PG_DB and PBPS_TEST_PG_OLD_DB"]
fn a_source_type_changed_while_its_rebuild_is_paused_refuses_the_resume() {
    let _ = server();
    servers(|url| {
        for (kind, setup, file, edit, undo, named) in [
            (
                "enum",
                "CREATE TYPE app.mood AS ENUM ('sad', 'ok', 'happy'); \
                 CREATE TABLE app.t (id integer, m app.mood)",
                "app.mood.type.yml",
                Some("ALTER TYPE app.mood ADD VALUE 'new'"),
                None,
                "declared type `app.mood` changed since planning",
            ),
            (
                "domain",
                "CREATE DOMAIN app.pos AS integer CONSTRAINT pos_ck CHECK (VALUE > 0); \
                 CREATE TABLE app.t (id integer, v app.pos)",
                "app.pos.type.yml",
                Some("ALTER DOMAIN app.pos ADD CONSTRAINT extra CHECK (VALUE < 1000000)"),
                Some("ALTER DOMAIN app.pos DROP CONSTRAINT extra"),
                "declared type `app.pos` changed since planning",
            ),
        ] {
            // An enum label cannot be taken back: its negative runs on a database of its own.
            for edited in [true, false] {
                let slug = format!("comments-resume-source-{kind}-{edited}");
                let own = OwnDatabase::new(url, &slug);
                let connection = own.connection();
                on_server(connection, &format!("CREATE SCHEMA app; {setup}"));
                let d = adopted(connection, &slug);
                let text = read(&d, file);
                let to = if kind == "enum" {
                    text.replacen(", happy", "", 1)
                } else {
                    text.replacen("type: integer", "type: bigint", 1)
                };
                assert_ne!(to, text, "{kind}: {text}");
                std::fs::write(schema_file(&d, file), to).unwrap();
                d.commit();
                // The column's retype is the next ALTER TABLE, and it fails: the replacement is
                // there, and the source stands beside it.
                let plan = d.dir.join("source.json");
                let stopped = stopped_staged(
                    &d,
                    connection,
                    &plan,
                    "CREATE FUNCTION public.pbps_stop() RETURNS event_trigger LANGUAGE plpgsql AS $$ \
                     BEGIN RAISE EXCEPTION 'stopped'; END $$; \
                     CREATE EVENT TRIGGER pbps_stop ON ddl_command_start WHEN TAG IN ('ALTER TABLE') \
                     EXECUTE FUNCTION public.pbps_stop()",
                );
                assert!(stopped.contains("statement 1 of"), "{kind}: {stopped}");
                let completed = latest_snapshot(connection).staged.unwrap().completed;
                assert_eq!(completed, 1, "{kind}");
                if edited {
                    on_server(connection, edit.unwrap());
                    let refused = resumed(&d, connection, &plan);
                    assert_ne!(code(&refused), 0, "{kind}: {}", said(&refused));
                    assert!(said(&refused).contains(named), "{kind}: {}", said(&refused));
                    assert!(
                        !said(&refused).contains("done (checkpoint"),
                        "{}",
                        said(&refused)
                    );
                    assert_eq!(
                        latest_snapshot(connection).staged.unwrap().completed,
                        completed,
                        "{kind}: a statement ran"
                    );
                    if let Some(undo) = undo {
                        on_server(connection, undo);
                        succeeds(resumed(&d, connection, &plan));
                        no_changes(&d, connection);
                    }
                } else {
                    succeeds(resumed(&d, connection, &plan));
                    no_changes(&d, connection);
                }
            }
        }
    });
}

/// The comment on a replacement's check, as SQL text for `COMMENT ... IS`.
fn scalar_check_comment(connection: &str, domain: &str) -> String {
    let sql = format!(
        "SELECT coalesce(quote_literal(obj_description(c.oid, 'pg_constraint')), 'NULL') \
         FROM pg_constraint c JOIN pg_type t ON t.oid = c.contypid \
         WHERE t.typname = '{domain}' AND c.conname = 'pos_ck'"
    );
    text_of(connection, &sql)
}

/// A comment of any object, changed while a staged apply is paused, is a difference from its
/// checkpoint: nothing of the plan ran between, so the resume holds the whole read to it. It is
/// refused naming the comment, before the next statement, so the completed count stays where it
/// was. Negative: the comment put back, the resume applies (DEC-3377.1).
#[test]
#[ignore = "needs PostgreSQL 18 and 16; set PBPS_TEST_PG_DB and PBPS_TEST_PG_OLD_DB"]
fn a_comment_changed_while_a_staged_apply_is_paused_refuses_the_resume_before_a_statement() {
    let _ = server();
    servers(|url| {
        for (name, edit, undo, label) in [
            (
                "table",
                "COMMENT ON TABLE app.t IS 'edited'",
                "COMMENT ON TABLE app.t IS NULL",
                "table `app.t` comment",
            ),
            (
                "column",
                "COMMENT ON COLUMN app.t.id IS 'edited'",
                "COMMENT ON COLUMN app.t.id IS NULL",
                "column `app.t.id` comment",
            ),
            (
                "index",
                "COMMENT ON INDEX app.t_ix IS 'edited'",
                "COMMENT ON INDEX app.t_ix IS NULL",
                "index `t_ix` of `app.t` comment",
            ),
        ] {
            let own = OwnDatabase::new(url, &format!("comments-resume-{name}"));
            let connection = own.connection();
            on_server(
                connection,
                "CREATE SCHEMA app; CREATE TABLE app.t (id integer); \
                 CREATE INDEX t_ix ON app.t (id)",
            );
            let d = adopted(connection, &format!("comments-resume-{name}"));
            // A new table with an index: one logical change, two statements.
            let text = read(&d, "app.t.yml");
            assert!(text.contains("t_ix"), "{text}");
            std::fs::write(
                schema_file(&d, "app.n.yml"),
                text.replace("app.t", "app.n").replace("t_ix", "n_ix"),
            )
            .unwrap();
            succeeds(d.run(&["plan", "--no-dev"]));
            d.commit();
            // The index's statement fails: the table is there when it runs.
            let plan = d.dir.join("paused.json");
            let stopped = stopped_staged(
                &d,
                connection,
                &plan,
                "CREATE FUNCTION public.pbps_stop() RETURNS event_trigger LANGUAGE plpgsql AS $$ \
                 BEGIN RAISE EXCEPTION 'stopped'; END $$; \
                 CREATE EVENT TRIGGER pbps_stop ON ddl_command_start WHEN TAG IN ('CREATE INDEX') \
                 EXECUTE FUNCTION public.pbps_stop()",
            );
            assert!(
                stopped.contains("statement 1 of 2 done"),
                "{name}: {stopped}"
            );
            let completed = || latest_snapshot(connection).staged.unwrap().completed;
            assert_eq!(completed(), 1, "{name}");
            on_server(connection, edit);
            let refused = resumed(&d, connection, &plan);
            assert_ne!(code(&refused), 0, "{name}: {}", said(&refused));
            assert!(said(&refused).contains(label), "{name}: {}", said(&refused));
            assert!(
                !said(&refused).contains("done (checkpoint"),
                "{}",
                said(&refused)
            );
            assert_eq!(completed(), 1, "{name}: the next statement ran");
            on_server(connection, undo);
            succeeds(resumed(&d, connection, &plan));
            assert_eq!(
                scalar(
                    connection,
                    "SELECT count(*) FROM pg_indexes WHERE indexname = 'n_ix'"
                ),
                1
            );
            no_changes(&d, connection);
        }
    });
}

/// A domain check whose `depends_on:` names a function the same plan creates is added after
/// the function, and its comment after the check (#2729). The plan only: applying such a plan
/// is refused with or without a comment, which is not this part's.
#[test]
#[ignore = "needs PostgreSQL 18 and 16; set PBPS_TEST_PG_DB and PBPS_TEST_PG_OLD_DB"]
fn a_deferred_domain_checks_comment_is_planned_after_the_check() {
    let _ = server();
    servers(|url| {
        let own = OwnDatabase::new(url, "comments-type-late-check");
        let connection = own.connection();
        on_server(
            connection,
            "CREATE SCHEMA app; \
             CREATE FUNCTION app.positive(i integer) RETURNS boolean LANGUAGE sql IMMUTABLE \
                 SET search_path = pg_catalog AS 'SELECT i > 0'; \
             CREATE DOMAIN app.pos AS integer CONSTRAINT pos_ck CHECK (app.positive(VALUE)); \
             COMMENT ON CONSTRAINT pos_ck ON DOMAIN app.pos IS 'by function'",
        );
        let d = adopted(connection, "comments-type-late-check");
        let target = OwnDatabase::new(url, "comments-type-late-check-rebuilt");
        let db = target.connection();
        on_server(db, "CREATE SCHEMA app");
        succeeds(d.run(&["baseline", "--db", db, "--reason", "empty database"]));
        // The scan does not read a domain's check for what it calls.
        let file = "app.pos.type.yml";
        let text = read(&d, file).replace(
            "domain: app.pos\n",
            "domain: app.pos\ndepends_on:\n  \"check::type::app.pos.pos_ck\": [app.positive(integer)]\n",
        );
        std::fs::write(schema_file(&d, file), text).unwrap();
        d.commit();
        let plan = d.dir.join("rebuild-plan.json");
        let sql = d.dir.join("rebuild-plan.sql");
        succeeds(d.run(&[
            "plan",
            "--db",
            db,
            "--out",
            plan.to_str().unwrap(),
            "--sql",
            sql.to_str().unwrap(),
        ]));
        let sql = std::fs::read_to_string(&sql).unwrap();
        let function = sql.find("FUNCTION \"app\".\"positive\"").expect("created");
        let check = sql
            .find("ADD CONSTRAINT \"pos_ck\"")
            .unwrap_or_else(|| panic!("not added late:\n{sql}"));
        let comment = sql.find("COMMENT ON CONSTRAINT \"pos_ck\"").unwrap();
        assert!(function < check && check < comment, "{sql}");
    });
}

/// Moves the declaration of `from` to `to`, with `renamed_from:`, its comments kept, and
/// records the identities.
fn renamed(d: &Demo, kind: &str, from: &str, to: &str, suffix: &str) {
    let old = format!("{from}{suffix}");
    // An earlier move of this file's object is recorded by now.
    let text: String = read(d, &old)
        .split_inclusive('\n')
        .filter(|line| !line.starts_with("renamed_from:"))
        .collect();
    let head = format!("{kind}: {from}\n");
    assert!(text.contains(&head), "{text}");
    std::fs::remove_file(schema_file(d, &old)).unwrap();
    std::fs::write(
        schema_file(d, &format!("{to}{suffix}")),
        text.replacen(&head, &format!("{kind}: {to}\nrenamed_from: {from}\n"), 1),
    )
    .unwrap();
    succeeds(d.run(&["plan", "--no-dev"]));
    d.commit();
}

/// In a rename chain each name is another object's before the apply than after it: the
/// closing guard compares the comments of one object, a type's and a domain check's as a
/// table's, so the plan applies and each keeps its own. Negative of the by-name reading: a
/// staged rename into another schema, which passes through a third address, applies too
/// (#2729).
#[test]
#[ignore = "needs PostgreSQL 18 and 16; set PBPS_TEST_PG_DB and PBPS_TEST_PG_OLD_DB"]
fn a_rename_chain_keeps_each_objects_own_comments() {
    let _ = server();
    servers(|url| {
        let own = OwnDatabase::new(url, "comments-type-chain");
        let connection = own.connection();
        let mut setup = "CREATE SCHEMA app; CREATE SCHEMA other".to_owned();
        for (name, n) in [("a", 1), ("b", 2)] {
            setup.push_str(&format!(
                "; CREATE TYPE app.{name} AS ENUM ('{name}'); \
                 COMMENT ON TYPE app.{name} IS 'enum {name}'; \
                 CREATE DOMAIN app.d{name} AS integer CONSTRAINT ck CHECK (VALUE > {n}); \
                 COMMENT ON DOMAIN app.d{name} IS 'domain {name}'; \
                 COMMENT ON CONSTRAINT ck ON DOMAIN app.d{name} IS 'domain check {name}'"
            ));
        }
        for (name, n) in [("x", 1), ("y", 2)] {
            setup.push_str(&format!(
                "; CREATE TABLE app.{name} (id integer, CONSTRAINT ck CHECK (id > {n})); \
                 CREATE INDEX ix_{name} ON app.{name} (id); \
                 COMMENT ON TABLE app.{name} IS 'table {name}'; \
                 COMMENT ON COLUMN app.{name}.id IS 'column {name}'; \
                 COMMENT ON CONSTRAINT ck ON app.{name} IS 'check {name}'; \
                 COMMENT ON INDEX app.ix_{name} IS 'index {name}'"
            ));
        }
        on_server(connection, &setup);
        let d = adopted(connection, "comments-type-chain");

        renamed(&d, "enum", "app.b", "app.c", ".type.yml");
        renamed(&d, "enum", "app.a", "app.b", ".type.yml");
        renamed(&d, "domain", "app.db", "app.dc", ".type.yml");
        renamed(&d, "domain", "app.da", "app.db", ".type.yml");
        apply_edit(&d, connection, false);
        for (held, was) in [("b", "a"), ("c", "b")] {
            assert!(type_comment(
                connection,
                &format!("app.{held}"),
                &format!("enum {was}")
            ));
            let domain = format!("app.d{held}");
            assert!(type_comment(connection, &domain, &format!("domain {was}")));
            let check = format!("domain check {was}");
            assert!(check_comment(connection, &domain, "ck", &check));
        }

        renamed(&d, "table", "app.y", "app.z", ".yml");
        renamed(&d, "table", "app.x", "app.y", ".yml");
        apply_edit(&d, connection, false);
        for (held, was) in [("y", "x"), ("z", "y")] {
            let table = format!("app.{held}");
            assert!(has_comment(connection, &table, 0, &format!("table {was}")));
            assert!(has_comment(connection, &table, 1, &format!("column {was}")));
            let check = format!("check {was}");
            assert!(constraint_comment(connection, &table, "ck", &check));
            let index = format!("app.ix_{was}");
            assert!(has_comment(connection, &index, 0, &format!("index {was}")));
        }

        renamed(&d, "domain", "app.dc", "other.moved", ".type.yml");
        let sql = apply_edit(&d, connection, true);
        assert!(sql.contains("SET SCHEMA"), "{sql}");
        assert!(sql.contains("RENAME TO"), "{sql}");
        assert!(type_comment(connection, "other.moved", "domain b"));
        let check = "domain check b";
        assert!(check_comment(connection, "other.moved", "ck", check));

        // Between the two statements the domain stands at a third address, where another
        // session's change is still seen: an event trigger clears the comment there.
        renamed(&d, "domain", "app.db", "other.late", ".type.yml");
        let plan = d.dir.join("moved.json");
        succeeds(d.run(&[
            "plan",
            "--db",
            connection,
            "--staged",
            "--out",
            plan.to_str().unwrap(),
        ]));
        on_server(
            connection,
            "CREATE FUNCTION public.pbps_concurrent_clear() RETURNS event_trigger \
             LANGUAGE plpgsql AS $$ BEGIN \
             IF obj_description(to_regtype('other.db'), 'pg_type') IS NOT NULL THEN \
               COMMENT ON DOMAIN other.db IS NULL; END IF; END $$; \
             CREATE EVENT TRIGGER pbps_concurrent_clear ON ddl_command_end \
             WHEN TAG IN ('ALTER DOMAIN') EXECUTE FUNCTION public.pbps_concurrent_clear()",
        );
        let refused = approved_apply(&d, connection, &plan, &["--allow", "rename", "--staged"]);
        on_server(
            connection,
            "DROP EVENT TRIGGER pbps_concurrent_clear; \
             DROP FUNCTION public.pbps_concurrent_clear()",
        );
        assert_ne!(code(&refused), 0, "{}", said(&refused));
        let refused = said(&refused);
        assert!(
            refused.contains("type `other.db` has a comment other than"),
            "{refused}"
        );
    });
}

/// A baseline revision that declares one type twice is read as its last declaration, comments
/// and all: the first one's comment is not kept beside the second's definition (#2729). The
/// working tree refuses such a pair; a committed revision may hold one. Negative: the revision
/// before the second file, which holds the comment, plans nothing.
#[test]
fn a_baseline_revision_with_two_declarations_of_a_type_does_not_mix_their_comments() {
    let d = Demo::new("comments-type-duplicate");
    let first = schema_file(&d, "a.type.yml");
    std::fs::write(&first, "enum: app.e\ndescription: first\nvalues: [a]\n").unwrap();
    succeeds(d.run(&["plan", "--no-dev"]));
    d.commit();
    let head = |d: &Demo| {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(&d.dir)
            .args(["rev-parse", "HEAD"])
            .output()
            .unwrap();
        stdout(&out).trim().to_owned()
    };
    let described = head(&d);
    let second = schema_file(&d, "b.type.yml");
    std::fs::write(&second, "enum: app.e\nvalues: [a]\n").unwrap();
    d.commit();
    let twice = head(&d);
    std::fs::remove_file(&second).unwrap();
    d.commit();
    let out = succeeds(d.run(&["plan", "--no-dev", "--since", &twice]));
    assert!(
        stdout(&out).contains("comment -> \"first\""),
        "{}",
        said(&out)
    );
    let out = succeeds(d.run(&["plan", "--no-dev", "--since", &described]));
    assert!(stdout(&out).contains("No changes"), "{}", said(&out));
}
