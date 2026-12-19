//! What a rebuild could not restate, asked of real SQLite databases.

use super::{DefaultProbe, PROBES_OPENED, judged};
use pbps_db::sqlite::{Connection, OpenMode};
use pbps_dialect::{NewKey, RebuildCheck, RebuildSequence, SchemaTest, WrittenTable};
use pbps_model::{
    ForeignKey, ObjectLocalName, ReferentialAction, Restated, StoredKey, StoredLayout, TableName,
};

use super::{
    Held, Object, Reason, Snapshot, Unrestatable, baseline, baselines, layout_in,
    moves_with_the_key, over_row_cap, precheck, schema_test, unrestatable, unrestatable_in,
};
use crate::catalog::text::qualifies;
use crate::catalog::{RawCatalog, assemble_with_left_out, read_raw};
use crate::ident;
use crate::tests::{Fresh, refusal};

/// [`Snapshot::refusal_to_plan`] of a catalog read for this one question.
fn refusal_to_plan(
    c: &Connection,
    table: &TableName,
    layout: &StoredLayout,
    max_rows: u64,
) -> Result<Option<String>, pbps_db::DbError> {
    Snapshot::read(c)?.refusal_to_plan(c, table, layout, max_rows)
}

fn database(sql: &str) -> Fresh {
    let mut db = Fresh::memory();
    db.connection()
        .execute_batch(sql)
        .unwrap_or_else(|e| panic!("{sql}: {e}"));
    db
}

fn asked(db: &mut Fresh, table: &str) -> Vec<Unrestatable> {
    unrestatable(db.connection(), table)
        .expect("reads")
        .expect("the table is there")
}

fn column(name: &str) -> Object {
    Object::Column(name.to_owned())
}

fn constraint(kind: &'static str, name: Option<&str>, on: &str) -> Object {
    Object::Constraint {
        kind,
        name: name.map(str::to_owned),
        on: on.to_owned(),
    }
}

#[test]
fn each_feature_the_model_cannot_hold_is_named_with_its_object() {
    use Reason::*;
    let table = || Object::Table("t".to_owned());
    let key = |on| constraint("unique constraint", None, on);
    let foreign = || constraint("foreign key", None, "p");
    let child = |clause: &str| {
        format!(
            "CREATE TABLE p(id integer PRIMARY KEY); \
             CREATE TABLE t(p integer REFERENCES p(id) {clause})"
        )
    };
    let named = |name| constraint("column constraint", Some(name), "a");
    let own = str::to_owned;
    let cases: Vec<(String, Vec<(Object, Reason)>)> = vec![
        (
            own("CREATE TABLE t(a integer) STRICT"),
            vec![(table(), Strict)],
        ),
        (
            own("CREATE TABLE t(a integer PRIMARY KEY, b text) WITHOUT ROWID"),
            // Written again without the words, the key would be the rowid.
            vec![
                (table(), WithoutRowid),
                (constraint("primary key", None, "a"), RowidAlias),
            ],
        ),
        (
            own("CREATE TABLE t(id integer PRIMARY KEY AUTOINCREMENT)"),
            vec![(constraint("primary key", None, "id"), Autoincrement)],
        ),
        (
            own("CREATE TABLE t(a text COLLATE NOCASE)"),
            vec![(column("a"), Collation)],
        ),
        (
            own("CREATE TABLE t(a integer, b integer GENERATED ALWAYS AS (a + 1) VIRTUAL)"),
            vec![(column("b"), Generated)],
        ),
        (
            own("CREATE TABLE t(a text, UNIQUE (a COLLATE NOCASE))"),
            vec![(key("a"), KeyCollation)],
        ),
        (
            own("CREATE TABLE t(a text, UNIQUE (a DESC))"),
            vec![(key("a"), KeyDirection)],
        ),
        (
            own("CREATE TABLE t(a text UNIQUE ON CONFLICT REPLACE)"),
            vec![(key("a"), ConflictClause)],
        ),
        (
            own("CREATE TABLE t(a text NOT NULL ON CONFLICT IGNORE)"),
            vec![(constraint("column constraint", None, "a"), ConflictClause)],
        ),
        (child("DEFERRABLE"), vec![(foreign(), Deferrable)]),
        (
            child("DEFERRABLE INITIALLY DEFERRED"),
            vec![(foreign(), Deferrable), (foreign(), Initially)],
        ),
        (child("MATCH FULL"), vec![(foreign(), Match)]),
        (
            own("CREATE TABLE p(id integer PRIMARY KEY); CREATE TABLE t(p integer REFERENCES p)"),
            vec![(foreign(), ImplicitReference { parent: "p".into() })],
        ),
        // Two clauses on one column: the finding says whose key is meant.
        (
            own(
                "CREATE TABLE p(id integer PRIMARY KEY); CREATE TABLE q(id integer PRIMARY KEY); \
                 CREATE TABLE t(x integer REFERENCES p REFERENCES q(id))",
            ),
            vec![(
                constraint("foreign key", None, "x"),
                ImplicitReference { parent: "p".into() },
            )],
        ),
        (
            own(
                "CREATE TABLE p(id integer PRIMARY KEY); CREATE TABLE q(id integer PRIMARY KEY); \
                 CREATE TABLE t(x integer REFERENCES p(id) REFERENCES q)",
            ),
            vec![(
                constraint("foreign key", None, "x"),
                ImplicitReference { parent: "q".into() },
            )],
        ),
        (
            own("CREATE TABLE t(a text CONSTRAINT required NOT NULL)"),
            vec![(named("required"), ColumnConstraintName)],
        ),
        (
            own("CREATE TABLE t(a text CONSTRAINT maybe NULL)"),
            vec![(named("maybe"), ColumnConstraintName)],
        ),
        (
            own("CREATE TABLE t(a text CONSTRAINT dflt DEFAULT 'x')"),
            vec![(named("dflt"), ColumnConstraintName)],
        ),
        (
            own("CREATE TABLE t(a integer CONSTRAINT positive CHECK (t.a > 0))"),
            vec![(
                constraint("check", Some("positive"), "t.a > 0"),
                QualifiedCheck,
            )],
        ),
        // The engine keeps the white space of a quoted type name, and a key
        // over it is not the rowid; the reader reads the word alone.
        (
            own("CREATE TABLE t(a \" integer \" CONSTRAINT k PRIMARY KEY)"),
            vec![(constraint("primary key", Some("k"), "a"), RowidAlias)],
        ),
        (
            own("CREATE TABLE t(a integer\u{a0}, PRIMARY KEY (a))"),
            vec![(constraint("primary key", None, "a"), RowidAlias)],
        ),
        // One entry for the column, however many are superseded.
        (
            own("CREATE TABLE t(a int DEFAULT 1 NOT NULL DEFAULT 2 DEFAULT 3)"),
            vec![(column("a"), SupersededDefault)],
        ),
    ];
    for (sql, expected) in cases {
        let expected: Vec<Unrestatable> = expected
            .into_iter()
            .map(|(object, reason)| Unrestatable { object, reason })
            .collect();
        // Asked in another case, as SQLite compares names.
        assert_eq!(asked(&mut database(&sql), "T"), expected, "{sql}");
    }
}

#[test]
fn a_constraint_the_reader_leaves_out_is_named() {
    let cases: [(&str, &str, Option<&str>, &[&str]); 6] = [
        (
            "CREATE TABLE p(a integer); \
             CREATE TABLE t(x integer, CONSTRAINT f FOREIGN KEY (x) REFERENCES p)",
            "foreign key",
            Some("f"),
            &["x"],
        ),
        // Unnamed in the file: the name the reader gave it is not reported.
        (
            "CREATE TABLE p(a integer); CREATE TABLE t(x integer REFERENCES p(a))",
            "foreign key",
            None,
            &["x"],
        ),
        (
            "CREATE TABLE t(a integer, CONSTRAINT u UNIQUE (a, a))",
            "unique constraint",
            Some("u"),
            &["a, a"],
        ),
        // Two alike in everything but their columns are told apart by them.
        (
            "CREATE TABLE t(a REFERENCES missing, b REFERENCES missing)",
            "foreign key",
            None,
            &["a", "b"],
        ),
        // A key compares by its column's collation, which is not read.
        (
            "CREATE TABLE t(a text COLLATE NOCASE CONSTRAINT u UNIQUE)",
            "unique constraint",
            Some("u"),
            &["a"],
        ),
        (
            "CREATE TABLE t(a text COLLATE NOCASE PRIMARY KEY)",
            "primary key",
            None,
            &["a"],
        ),
    ];
    for (sql, kind, name, on) in cases {
        let left_out: Vec<Object> = asked(&mut database(sql), "t")
            .into_iter()
            .filter(|found| matches!(found.reason, Reason::LeftOut(_)))
            .map(|found| found.object)
            .collect();
        let expected: Vec<Object> = on.iter().map(|on| constraint(kind, name, on)).collect();
        assert_eq!(left_out, expected, "{sql}");
    }
}

#[test]
fn a_table_the_reader_does_not_read_is_named_whole() {
    for sql in [
        "CREATE TABLE t(a integer, CONSTRAINT c CHECK (a > 0), CONSTRAINT c CHECK (a < 9))",
        "CREATE VIRTUAL TABLE t USING fts5(a)",
    ] {
        let mut db = database(&format!("{sql}; CREATE TABLE plain(a integer)"));
        let found = asked(&mut db, "t");
        assert_eq!(found.len(), 1, "{sql}: {found:?}");
        assert_eq!(found[0].object, Object::Table("t".to_owned()), "{sql}");
        assert!(matches!(found[0].reason, Reason::NotRead(_)), "{sql}");
        // Another table's trouble is not this one's.
        assert_eq!(asked(&mut db, "plain"), [], "{sql}");
    }
}

#[test]
fn a_table_under_a_rename_s_intermediate_name_is_there_and_not_read() {
    let mut db = database("CREATE TABLE __pbps_rename_u1(a integer)");
    let found = asked(&mut db, "__PBPS_RENAME_U1");
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(
        found[0].object,
        Object::Table("__pbps_rename_u1".to_owned())
    );
    assert!(matches!(found[0].reason, Reason::NotRead(_)), "{found:?}");
    let absent = unrestatable(db.connection(), "__pbps_rename_u2").expect("reads");
    assert_eq!(absent, None);
}

#[test]
fn a_table_the_reader_does_not_list_is_there_and_not_read() {
    let mut db = database(
        "CREATE VIRTUAL TABLE docs USING fts5(body);
         CREATE TABLE s(id integer PRIMARY KEY AUTOINCREMENT); INSERT INTO s DEFAULT VALUES;
         CREATE INDEX ix ON s(id); ANALYZE; CREATE VIEW v AS SELECT 1 AS a;
         CREATE TRIGGER trg AFTER INSERT ON s BEGIN SELECT 1; END;
         CREATE TABLE __pbps_state(a)",
    );
    for (asked_for, name) in [
        ("DOCS_data", "docs_data"),
        ("sqlite_sequence", "sqlite_sequence"),
        ("sqlite_stat1", "sqlite_stat1"),
        ("sqlite_schema", "sqlite_schema"),
    ] {
        let found = asked(&mut db, asked_for);
        assert_eq!(found.len(), 1, "{asked_for}: {found:?}");
        assert_eq!(found[0].object, Object::Table(name.to_owned()));
        assert!(matches!(found[0].reason, Reason::NotRead(_)), "{found:?}");
    }
    // Negative: what is no table, or the ledger's, is no table here.
    for none in ["v", "ix", "trg", "__pbps_state", "docs_dat"] {
        let found = unrestatable(db.connection(), none).expect("reads");
        assert_eq!(found, None, "{none}");
    }
}

#[test]
fn a_key_that_is_the_rowid_or_never_was_is_not_reported() {
    for sql in [
        "CREATE TABLE t(a \"integer\" PRIMARY KEY)",
        "CREATE TABLE t(a InTeGeR, PRIMARY KEY (a))",
        "CREATE TABLE t(a int PRIMARY KEY)",
        "CREATE TABLE t(a \" int \" PRIMARY KEY)",
        "CREATE TABLE t(a integer(5) PRIMARY KEY)",
        "CREATE TABLE t(a integer, b integer, PRIMARY KEY (a, b))",
        "CREATE TABLE t(a \" integer \" UNIQUE)",
    ] {
        assert_eq!(asked(&mut database(sql), "t"), [], "{sql}");
    }
}

#[test]
fn a_plain_table_has_nothing_unrestatable() {
    let mut db = database(
        "CREATE TABLE p(id integer PRIMARY KEY);
         CREATE TABLE t(
             t integer,
             a text NOT NULL DEFAULT 'x' CONSTRAINT u UNIQUE,
             b int DEFAULT 1 NOT NULL NOT NULL,
             p integer NULL NULL CONSTRAINT f REFERENCES p(id),
             CONSTRAINT positive CHECK (t > 0),
             CHECK (a <> 't.a'),
             CHECK (length(a) > 0 /* t.a */));
         CREATE INDEX i ON t(a COLLATE NOCASE);
         CREATE TRIGGER g AFTER INSERT ON t BEGIN SELECT 1; END;
         CREATE VIEW v AS SELECT a FROM t",
    );
    // The index with a collation is the reader's to leave out, and has its own
    // text to be made again from.
    assert_eq!(asked(&mut db, "t"), []);
    // Not there is not "nothing to lose".
    for absent in ["missing", "v", "__pbps_state"] {
        assert_eq!(
            unrestatable(db.connection(), absent).expect("reads"),
            None,
            "{absent}"
        );
    }
}

#[test]
fn a_database_that_cannot_be_read_is_an_error_and_not_an_absent_table() {
    let mut db = Fresh::file();
    db.connection()
        .execute_batch("CREATE TABLE t(a integer)")
        .expect("ddl");
    let other = Connection::open(db.path(), OpenMode::ExistingOnly).expect("opens");
    other.execute_batch("BEGIN EXCLUSIVE").expect("locks");
    for table in ["t", "missing"] {
        assert!(unrestatable(db.connection(), table).is_err(), "{table}");
    }
}

#[test]
fn a_check_that_names_its_table_cannot_be_created_under_another_name() {
    for check in ["t.a > 0", "\"T\".\"a\" > 0"] {
        let under = |name: &str| format!("CREATE TABLE {name}(a integer, CHECK ({check}))");
        assert_eq!(refusal(&under("t")), "", "{check}");
        let said = refusal(&under("__pbps_rename_u1"));
        assert!(said.contains("no such column"), "{check}: {said}");
        let found = asked(&mut database(&under("t")), "t");
        assert_eq!(found.len(), 1, "{check}: {found:?}");
        assert_eq!(found[0].reason, Reason::QualifiedCheck, "{check}");
    }
}

#[test]
fn a_qualifier_is_a_name_before_a_dot_in_any_spelling() {
    for qualified in [
        "t.a > 0",
        "T . a > 0",
        "main.t.a > 0",
        "[t].a > 0",
        "`t`.a > 0",
        "'t'.a > 0",
        "1 + t./* c */a",
    ] {
        assert!(qualifies(qualified, "t"), "{qualified}");
    }
    for other in [
        "t > 0",
        "u.t > 0",
        "tt.a > 0",
        "a <> 't.a'",
        "a > 0 /* t.a */",
        "a > 1.5",
        "t(a) > 0",
    ] {
        assert!(!qualifies(other, "t"), "{other}");
    }
}

/// A mark for the table `t` of columns `a` and `b`, with nothing else asked.
fn mark() -> RebuildCheck {
    RebuildCheck {
        table: TableName::new("main", "t"),
        columns: vec!["a".into(), "b".into()],
        layout: StoredLayout::default(),
        statistics: false,
        max_rows: pbps_model::DEFAULT_REBUILD_MAX_ROWS,
        key_changes: false,
        sequence: None,
        new_key: None,
        written_for_default: Vec::new(),
        restated: Vec::new(),
        schema_test: None,
    }
}

/// [`mark`] with the order and the statistics the database made by `sql`
/// holds, which is what a plan made from it carries.
fn planned(sql: &str) -> RebuildCheck {
    let mut db = database(&["PRAGMA foreign_keys = OFF; ", sql].concat());
    let found = baseline(db.connection(), "t", "t")
        .expect(sql)
        .expect("the table is there");
    RebuildCheck {
        layout: found.layout,
        statistics: found.statistics,
        ..mark()
    }
}

/// What the precheck says of a database made by `sql`, inside a rebuild's
/// setting of foreign keys.
fn checked(sql: &str, check: &RebuildCheck) -> Result<(), String> {
    let mut db = database(&["PRAGMA foreign_keys = OFF; ", sql].concat());
    precheck(db.connection(), check).map_err(|error| error.to_string())
}

fn lost(sql: &str, check: &RebuildCheck, words: &str) {
    let said = checked(sql, check).expect_err(sql);
    assert!(
        said.contains("the rebuild of `main.t`") && said.contains(words),
        "{sql}: {said}"
    );
}

const PLAIN: &str = "CREATE TABLE t(a integer, b text)";

/// The text of a default only approximates the engine's test of a constant, so
/// the precheck asks the engine for each column the copy would leave NULL
/// (DEC-3544.7): a default it adds in place, which would fill the rows that
/// exist, refuses the rebuild by name, and one it does not passes. The probe
/// leaves nothing: no row, no temporary table and no moved schema version.
#[test]
fn a_default_the_engine_adds_in_place_refuses_a_rebuild_that_would_leave_the_rows_null() {
    let nulling = |default: &str| RebuildCheck {
        written_for_default: vec![("c".into(), default.to_owned())],
        columns: vec!["a".into(), "b".into()],
        ..mark()
    };
    let table = "CREATE TABLE t(a integer, b text); INSERT INTO t VALUES (1, 'x')";
    // The engine adds each of these in place and gives the rows its value.
    for default in [
        "(CAST(1 AS text))",
        "(- -1)",
        "\"a\"",
        "(1 IS NULL)",
        "1_000",
    ] {
        let said = checked(table, &nulling(default)).expect_err(default);
        assert!(
            said.contains("the rebuild of `main.t`: the engine adds `main.t`.`c` in place")
                && said.contains("would not leave the rows that exist what that add does")
                && said.ends_with("nothing was changed"),
            "{default}: {said}"
        );
    }
    // It does not add these: the plan's NULL is the rule (DEC-3544.6).
    for default in [
        "CURRENT_TIMESTAMP",
        "(1+1)",
        "(random())",
        "(datetime('now'))",
    ] {
        assert_eq!(checked(table, &nulling(default)), Ok(()), "{default}");
    }
    // Nothing of the database moves.
    let mut db = database(&["PRAGMA foreign_keys = OFF; ", table].concat());
    let version = |db: &mut crate::tests::Fresh| {
        db.connection()
            .query("PRAGMA schema_version", &[])
            .expect("version")[0]
            .integer(0)
            .expect("number")
    };
    let before = version(&mut db);
    precheck(db.connection(), &nulling("(CAST(1 AS text))")).expect_err("refused");
    assert_eq!(version(&mut db), before);
    let temp = db
        .connection()
        .query("SELECT count(*) FROM sqlite_temp_master", &[])
        .expect("temp");
    assert_eq!(temp[0].integer(0).expect("number"), 0);
    // No column to ask about asks nothing.
    assert_eq!(
        checked(
            table,
            &RebuildCheck {
                columns: vec!["a".into(), "b".into()],
                ..mark()
            }
        ),
        Ok(())
    );
}

/// The text of a default comes from the declarations, or from a saved plan
/// that was edited by hand and is guarded only by its checksum. The probe runs
/// it as one statement, so no text can run a second one: it ends the apply's
/// transaction, drops a table or leaves the savepoint (DEC-3544.7). Each of
/// these leaves `main` as it was, the transaction open and the savepoints as
/// they stood, whether the engine takes it or not; the ones that hold more than
/// one statement are errors, and so a refusal, not an answer.
#[test]
fn a_default_text_that_holds_more_than_one_statement_runs_nothing_and_is_refused() {
    let table = "CREATE TABLE t(a integer, b text); INSERT INTO t VALUES (1, 'x')";
    let texts = [
        "1; CREATE TABLE main.z(a)",
        "1); DROP TABLE main.t; --",
        "1 /*",
        "(1",
        "1; COMMIT",
        "1; ROLLBACK TO x",
        "1; RELEASE x",
        "1; ROLLBACK",
        "1; DROP TABLE main.t",
        "1; PRAGMA foreign_keys = ON",
    ];
    for text in texts {
        let mut db = database(&["PRAGMA foreign_keys = OFF; ", table].concat());
        let c = db.connection();
        c.execute_batch("BEGIN; SAVEPOINT outer_one").unwrap();
        let version = |c: &pbps_db::sqlite::Connection| {
            c.query("PRAGMA schema_version", &[]).unwrap()[0]
                .integer(0)
                .unwrap()
        };
        let before = version(c);
        let direct = DefaultProbe::open().unwrap().adds_in_place(text);
        let check = RebuildCheck {
            written_for_default: vec![("c".into(), text.to_owned())],
            columns: vec!["a".into(), "b".into()],
            ..mark()
        };
        let checked = precheck(c, &check);
        // Two statements are an error; text that only ends the expression badly
        // is the engine's syntax error, which is no in-place add.
        let two = text.contains(';');
        assert!(
            if two {
                direct.is_err()
            } else {
                matches!(direct, Ok(false))
            },
            "{text}: {direct:?}"
        );
        if two {
            let said = checked.expect_err(text).to_string();
            assert!(
                said.contains("holds more than one statement"),
                "{text}: {said}"
            );
        } else {
            assert!(checked.is_ok(), "{text}: {checked:?}");
        }
        // `main` is as it was: its table, its row, no table of the text's, the
        // same version, and foreign keys as they were.
        let names = c
            .query("SELECT name FROM sqlite_master ORDER BY name", &[])
            .unwrap();
        assert_eq!(names.len(), 1, "{text}");
        assert_eq!(version(c), before, "{text}");
        let rows = c.query("SELECT count(*) FROM t", &[]).unwrap();
        assert_eq!(rows[0].integer(0).unwrap(), 1, "{text}");
        let enforced = c.query("PRAGMA foreign_keys", &[]).unwrap();
        assert_eq!(enforced[0].integer(0).unwrap(), 0, "{text}");
        // The transaction is open and the savepoint stack is as before: the
        // outer savepoint releases, and the transaction commits.
        c.execute_batch("RELEASE outer_one").expect(text);
        c.execute_batch("COMMIT").expect(text);
    }
    // Negative: a text that is one statement still answers, either way.
    let mut db = database(&["PRAGMA foreign_keys = OFF; ", table].concat());
    let _ = db.connection();
    let probe = DefaultProbe::open().unwrap();
    assert!(matches!(probe.adds_in_place("1_000"), Ok(true)));
    assert!(matches!(
        probe.adds_in_place("CURRENT_TIMESTAMP"),
        Ok(false)
    ));
    // The one connection serves every column: asking again does not collide
    // with a column an earlier answer added.
    assert!(matches!(probe.adds_in_place("1_000"), Ok(true)));
}

/// Only the engine's own SQL error for the probe's statement says the default is
/// not added in place; any other error (busy, locked, interrupt, no memory, a
/// full or read-only store) is the error it is, not an answer (DEC-3544.7). The
/// codes are what the driver carries (measured: the extended code, as a string;
/// every refusal of a default is 1, a missing collation 257, two statements
/// none). Reworded, the driver's message for two statements is still an error.
#[test]
fn an_error_that_is_not_the_engines_judgement_of_the_default_is_an_error() {
    let driver = |code: Option<&str>, message: &str| {
        Err(pbps_db::DbError::Driver {
            code: code.map(str::to_owned),
            message: message.to_owned(),
            diagnostic: None,
        })
    };
    for judgement in [
        "Cannot add a column with non-constant default",
        "incomplete input",
    ] {
        assert!(matches!(
            judged(driver(Some("1"), judgement), "x"),
            Ok(false)
        ));
    }
    assert!(matches!(
        judged(driver(Some("257"), "no such collation"), "x"),
        Ok(false)
    ));
    assert!(matches!(judged(Ok(0), "x"), Ok(true)));
    // Busy (5), locked (6), no memory (7), read-only (8), interrupt (9), I/O
    // (10, and 266 with its extended bits), full (13), cannot open (14).
    for code in ["5", "6", "7", "8", "9", "10", "266", "13", "14", "517"] {
        let said = judged(driver(Some(code), "database is locked"), "x")
            .expect_err(code)
            .to_string();
        assert!(said.contains("database is locked"), "{code}: {said}");
    }
    // No code and another message, and two statements by a reworded message.
    assert!(judged(driver(None, "something else"), "x").is_err());
    assert!(judged(driver(None, "Several statements"), "1; COMMIT").is_err());
    let said = judged(driver(None, "Multiple statements provided"), "1; COMMIT")
        .expect_err("two statements")
        .to_string();
    assert!(said.contains("holds more than one statement"), "{said}");

    // For real: an apply connection that cannot write (`query_only`) is no
    // matter to the probe, which is not on it: the answer is the engine's.
    let mut db = database("PRAGMA foreign_keys = OFF; CREATE TABLE t(a integer, b text)");
    let c = db.connection();
    c.execute_batch("PRAGMA query_only = ON").unwrap();
    let check = RebuildCheck {
        written_for_default: vec![("c".into(), "(CAST(1 AS text))".to_owned())],
        columns: vec!["a".into(), "b".into()],
        ..mark()
    };
    let said = precheck(c, &check).expect_err("refused").to_string();
    assert!(
        said.contains("the engine adds `main.t`.`c` in place"),
        "{said}"
    );
}

/// The probe runs on a connection of its own, so the apply's connection keeps
/// what it holds (DEC-3544.7): `last_insert_rowid()`, `changes()` and
/// `total_changes()` (which a `ROLLBACK TO` does not restore: measured, 5 became
/// 1 and 7 became 8), its schema versions and temporary objects, and a
/// `NOT NULL DEFAULT (last_insert_rowid())` column the copy fills reads the
/// same value as with no probe at all (measured: 4, and 1 once the probe had
/// run on the connection). One probe connection serves every column.
#[test]
fn the_probe_leaves_the_apply_connection_as_it_was() {
    let history = "CREATE TABLE t(a integer, b text); CREATE TABLE log(x); \
                   INSERT INTO t VALUES (1, 'x'); INSERT INTO t VALUES (2, 'y'); \
                   INSERT INTO log VALUES (1); INSERT INTO log VALUES (2); \
                   INSERT INTO log VALUES (3); INSERT INTO log VALUES (4)";
    let state = |c: &pbps_db::sqlite::Connection| {
        let one = |sql: &str| c.query(sql, &[]).unwrap()[0].integer(0).unwrap();
        [
            one("SELECT last_insert_rowid()"),
            one("SELECT changes()"),
            one("SELECT total_changes()"),
            one("PRAGMA data_version"),
            one("PRAGMA main.schema_version"),
            one("PRAGMA temp.schema_version"),
            one("SELECT count(*) FROM sqlite_temp_master"),
        ]
    };
    let copied = |c: &pbps_db::sqlite::Connection| {
        c.execute_batch(
            "CREATE TABLE n(a integer, c integer NOT NULL DEFAULT (last_insert_rowid())); \
             INSERT INTO n(a) SELECT a FROM t",
        )
        .unwrap();
        c.query("SELECT group_concat(c) FROM n", &[]).unwrap()[0]
            .text(0)
            .unwrap()
            .to_owned()
    };
    let asked = RebuildCheck {
        written_for_default: ["(1+1)", "(random())", "(CAST(1 AS text))"]
            .iter()
            .enumerate()
            .map(|(at, text)| (format!("c{at}").into(), (*text).to_owned()))
            .collect(),
        columns: vec!["a".into(), "b".into()],
        ..mark()
    };
    let mut quiet = database(&["PRAGMA foreign_keys = OFF; ", history].concat());
    let mut probed = database(&["PRAGMA foreign_keys = OFF; ", history].concat());
    let (without, with) = (quiet.connection(), probed.connection());
    assert_eq!(state(without), state(with));
    let opened = PROBES_OPENED.with(std::cell::Cell::get);
    let said = precheck(with, &asked).expect_err("the third is added in place");
    assert!(said.to_string().contains("`c2` in place"), "{said}");
    assert_eq!(
        PROBES_OPENED.with(std::cell::Cell::get),
        opened + 1,
        "one probe connection for three columns"
    );
    assert_eq!(
        state(without),
        state(with),
        "nothing of the connection moved"
    );
    assert_eq!(copied(without), copied(with));
    // Negative: the value is the history's, not a constant of the probe: the
    // last row written before the copy gives the rowid the connection held.
    assert_ne!(copied_value_of(&mut database(history)), "1,1");
}

/// The value a `last_insert_rowid()` default gives after `history`'s inserts.
fn copied_value_of(db: &mut crate::tests::Fresh) -> String {
    let c = db.connection();
    c.execute_batch(
        "CREATE TABLE n(a integer, c integer NOT NULL DEFAULT (last_insert_rowid())); \
         INSERT INTO n(a) SELECT a FROM t",
    )
    .unwrap();
    c.query("SELECT group_concat(c) FROM n", &[]).unwrap()[0]
        .text(0)
        .unwrap()
        .to_owned()
}

/// A default's reading depends on the library and its settings, which the probe
/// connection and the apply's share: both are opened and set up by the one
/// driver. Measured on 112 spellings, no pragma changes the engine's answer
/// (`legacy_alter_table`, `foreign_keys`, `trusted_schema`, `defensive`,
/// `DQS_DDL`, `DQS_DML`), and the tool registers no function or collation. The
/// double-quoted word, whose meaning is the setting's (a gap spelling), answers
/// the same on both.
#[test]
fn the_probe_connection_answers_as_the_apply_connection_does() {
    let mut db = database("CREATE TABLE t(a integer, b text); INSERT INTO t VALUES (1, 'x')");
    let apply = db.connection();
    let probe = DefaultProbe::open().unwrap();
    for text in [
        "\"a\"",
        "\"zz\"",
        "'a'",
        "(1+1)",
        "(random())",
        "1_000",
        "(CAST(1 AS text))",
        "CURRENT_TIMESTAMP",
        "(abs(-1))",
        "(- -1)",
    ] {
        let there = apply.execute(&format!("ALTER TABLE t ADD COLUMN q DEFAULT {text}"), &[]);
        let here = probe.adds_in_place(text);
        assert_eq!(
            there.is_ok(),
            matches!(here, Ok(true)),
            "{text}: {there:?} {here:?}"
        );
        if there.is_ok() {
            apply.execute_batch("ALTER TABLE t DROP COLUMN q").unwrap();
        }
    }
}

#[test]
fn a_table_that_holds_nothing_a_rebuild_would_lose_passes() {
    assert_eq!(checked(PLAIN, &mark()), Ok(()));
}

/// With enforcement on, dropping the table deletes the rows that cascade.
#[test]
fn a_connection_that_enforces_foreign_keys_is_refused() {
    let mut db = database(&["PRAGMA foreign_keys = ON; ", PLAIN].concat());
    let said = precheck(db.connection(), &mark())
        .expect_err("enforced")
        .to_string();
    assert!(said.contains("foreign keys off"), "{said}");
}

#[test]
fn a_table_that_is_not_there_or_holds_what_the_model_cannot_is_refused() {
    lost("CREATE TABLE u(a, b)", &mark(), "no such table");
    lost(
        "CREATE TABLE t(a integer, b text COLLATE NOCASE)",
        &mark(),
        "COLLATE",
    );
}

#[test]
fn columns_other_than_the_plans_or_in_another_order_are_refused() {
    for sql in [
        "CREATE TABLE t(b text, a integer)",
        "CREATE TABLE t(a integer, b text, c text)",
        "CREATE TABLE t(a integer)",
    ] {
        lost(sql, &mark(), "plan again");
    }
}

#[test]
fn a_trigger_of_the_table_is_refused_by_name() {
    let trigger = "CREATE TRIGGER kept AFTER INSERT ON t BEGIN SELECT 1; END";
    lost(&[PLAIN, "; ", trigger].concat(), &mark(), "`kept`");
    // Negative: one the plan dropped earlier is gone, and one of another table
    // is not the rebuild's to lose.
    let dropped = [PLAIN, "; ", trigger, "; DROP TRIGGER kept"].concat();
    assert_eq!(checked(&dropped, &mark()), Ok(()));
    let other = [
        PLAIN,
        "; CREATE TABLE u(a); ",
        "CREATE TRIGGER theirs AFTER INSERT ON u BEGIN SELECT * FROM t; END",
    ]
    .concat();
    assert_eq!(checked(&other, &mark()), Ok(()));
}

#[test]
fn an_index_the_declarations_do_not_hold_is_refused_by_name() {
    let sql = [PLAIN, "; CREATE INDEX extra ON t(a)"].concat();
    lost(&sql, &mark(), "`extra`");
    // Negative: a listed one is written again, and a constraint's own index is
    // part of the table's text.
    assert_eq!(checked(&sql, &planned(&sql)), Ok(()));
    let own = "CREATE TABLE t(a integer, b text, UNIQUE (b))";
    assert_eq!(checked(own, &planned(own)), Ok(()));
}

#[test]
fn a_changing_key_that_another_table_references_without_a_column_is_refused() {
    let table = "CREATE TABLE t(a integer PRIMARY KEY, b text)";
    let implicit = [table, "; CREATE TABLE c(p REFERENCES T)"].concat();
    let named = [table, "; CREATE TABLE c(p REFERENCES t(a))"].concat();
    let stands = planned(table);
    let mut changes = stands.clone();
    changes.key_changes = true;
    lost(&implicit, &changes, "`c`");
    // Negative: a named column stays what it is, and a key that stays moves
    // nothing.
    assert_eq!(checked(&named, &changes), Ok(()));
    assert_eq!(checked(&implicit, &stands), Ok(()));
}

#[test]
fn a_row_that_would_be_given_a_rowid_by_itself_is_refused() {
    let mut promoted = mark();
    promoted.new_key = Some(NewKey::From("a".into()));
    let null = [PLAIN, "; INSERT INTO t VALUES (NULL, 'x')"].concat();
    let held = [PLAIN, "; INSERT INTO t VALUES (7, 'x')"].concat();
    lost(&null, &promoted, "NULL");
    assert_eq!(checked(&held, &promoted), Ok(()));

    let mut unfilled = mark();
    unfilled.new_key = Some(NewKey::Unfilled("id".into()));
    lost(&held, &unfilled, "no value");
    assert_eq!(checked(PLAIN, &unfilled), Ok(()));
}

/// `FOREIGN KEY (from) REFERENCES parent (to)`, as a plan declares it.
fn written(
    name: &str,
    from: &[&str],
    parent: &str,
    to: &[&str],
    on_delete: ReferentialAction,
    on_update: ReferentialAction,
) -> (ObjectLocalName, ForeignKey) {
    let columns = |names: &[&str]| names.iter().map(|name| (*name).into()).collect();
    let key = ForeignKey {
        columns: columns(from),
        references_table: TableName::new("main", parent),
        references_columns: columns(to),
        on_delete,
        on_update,
    };
    (name.into(), key)
}

/// What a rebuild relies on: SQLite takes the keys to one parent in the order
/// of a child's text, the child tables last made first, and a table's checks in
/// the order of its text. A library that changes any of these fails here.
#[test]
fn sqlite_lets_the_order_of_keys_and_of_their_tables_decide_a_delete() {
    let allowed = |sql: &str| {
        let mut db = database(sql);
        db.connection().execute_batch("DELETE FROM p").is_ok()
    };
    let one_child = |first: &str, second: &str| {
        let key = |on: &str| match on {
            "CASCADE" => "FOREIGN KEY (a) REFERENCES p(id) ON DELETE CASCADE",
            _ => "FOREIGN KEY (b) REFERENCES p(id) ON DELETE RESTRICT",
        };
        allowed(&format!(
            "CREATE TABLE p(id INTEGER PRIMARY KEY); CREATE TABLE t(a, b, {}, {}); \
             INSERT INTO p VALUES (1); INSERT INTO t VALUES (1, 1)",
            key(first),
            key(second)
        ))
    };
    assert!(!one_child("CASCADE", "RESTRICT"));
    assert!(one_child("RESTRICT", "CASCADE"));
    // Of two keys of one definition the one declared last takes its place.
    assert!(allowed(
        "CREATE TABLE p(id INTEGER PRIMARY KEY); CREATE TABLE t(a, b, \
         FOREIGN KEY (a) REFERENCES p(id) ON DELETE CASCADE, \
         FOREIGN KEY (b) REFERENCES p(id) ON DELETE RESTRICT, \
         FOREIGN KEY (a) REFERENCES p(id) ON DELETE CASCADE); \
         INSERT INTO p VALUES (1); INSERT INTO t VALUES (1, 1)"
    ));
    let cascades = "CREATE TABLE x(id INTEGER PRIMARY KEY REFERENCES p(id) ON DELETE CASCADE)";
    let restricts = "CREATE TABLE y(p REFERENCES p(id) ON DELETE RESTRICT, \
                     x REFERENCES x(id) ON DELETE CASCADE)";
    let two_tables = |first: &str, second: &str| {
        allowed(&format!(
            "PRAGMA foreign_keys = OFF; CREATE TABLE p(id INTEGER PRIMARY KEY); {first}; {second}; \
             PRAGMA foreign_keys = ON; INSERT INTO p VALUES (1); INSERT INTO x VALUES (1); \
             INSERT INTO y VALUES (1, 1)"
        ))
    };
    assert!(!two_tables(cascades, restricts));
    assert!(two_tables(restricts, cascades));
    // The same action twice, seen by the child's own `CHECK` between them.
    let nulls = |first: &str, second: &str| {
        let key = |on: &str| format!("FOREIGN KEY ({on}) REFERENCES p(id) ON DELETE SET NULL");
        allowed(&format!(
            "CREATE TABLE p(id INTEGER PRIMARY KEY); CREATE TABLE t(a, b, {}, {}, \
             CHECK (b IS NOT NULL OR a IS NULL)); \
             INSERT INTO p VALUES (1); INSERT INTO t VALUES (1, 1)",
            key(first),
            key(second)
        ))
    };
    assert_ne!(nulls("a", "b"), nulls("b", "a"));

    // A conflict on two rules is met by the one made last, so an upsert with no
    // target updates that one's row.
    let hit = |schema: &str| {
        let mut db = database(&format!(
            "{schema}; INSERT INTO t VALUES (1, '1', 'r'), (2, '2', 'r'); \
             INSERT INTO t VALUES (1, '2', 'new') ON CONFLICT DO UPDATE SET n = 'hit'"
        ));
        let rows = db
            .connection()
            .query("SELECT b FROM t WHERE n = 'hit'", &[])
            .expect("reads");
        rows[0].text(0).expect("text").to_owned()
    };
    let t = |rules: &str| format!("CREATE TABLE t(a INT, b text, n text{rules})");
    let (ia, ib) = (
        "CREATE UNIQUE INDEX ia ON t(a)",
        "CREATE UNIQUE INDEX ib ON t(b)",
    );
    for (schema, row) in [
        (format!("{}; {ia}; {ib}", t("")), "2"),
        (format!("{}; {ib}; {ia}", t("")), "1"),
        (t(", UNIQUE(a), UNIQUE(b)"), "2"),
        (t(", UNIQUE(b), UNIQUE(a)"), "1"),
        (t(", PRIMARY KEY(a), UNIQUE(b)"), "2"),
        (t(", UNIQUE(b), PRIMARY KEY(a)"), "1"),
        (format!("{}; {ib}", t(", UNIQUE(a)")), "2"),
        (format!("{}; {ia}", t(", UNIQUE(b)")), "1"),
        // Of two of one definition, the one made last takes its place.
        (
            format!("{}; {ia}; {ib}; CREATE UNIQUE INDEX ia2 ON t(a)", t("")),
            "1",
        ),
    ] {
        assert_eq!(hit(&schema), row, "{schema}");
    }

    // Checks are asked in the order of the text, and the first to fail ends
    // the row: `OR IGNORE` skips it, or a later check is never reached.
    let ignored = |checks: &str| {
        let mut db = database(&format!("CREATE TABLE t(a, {checks})"));
        db.connection()
            .execute_batch("INSERT OR IGNORE INTO t VALUES (-9223372036854775808)")
            .is_ok()
    };
    assert!(ignored("CHECK (a > 0), CHECK (abs(a) > 0)"));
    assert!(!ignored("CHECK (abs(a) > 0), CHECK (a > 0)"));
}

/// Two keys, two checks, two foreign keys and two indexes, each against the
/// order of its name.
const ORDERED: &str = "CREATE TABLE p(id INTEGER PRIMARY KEY); CREATE TABLE t(a integer, b text, \
     CONSTRAINT u2 UNIQUE (b), CONSTRAINT u1 UNIQUE (a), \
     CONSTRAINT c2 CHECK (a > 0), CONSTRAINT c1 CHECK (a < 9), \
     CONSTRAINT f2 FOREIGN KEY (a) REFERENCES p(id), \
     CONSTRAINT f1 FOREIGN KEY (a) REFERENCES p(id)); \
     CREATE INDEX i2 ON t(a); CREATE INDEX i1 ON t(b)";

fn locals(names: &[&str]) -> Vec<ObjectLocalName> {
    names
        .iter()
        .map(|name| ObjectLocalName::new(*name))
        .collect()
}

fn unique(name: &str) -> StoredKey {
    StoredKey::Unique(name.into())
}

#[test]
fn the_order_read_is_the_texts_for_constraints_and_the_making_for_indexes() {
    let read = planned(ORDERED).layout;
    assert_eq!(
        read,
        StoredLayout {
            keys: vec![unique("u2"), unique("u1")],
            checks: locals(&["c2", "c1"]),
            foreign_keys: locals(&["f2", "f1"]),
            indexes: locals(&["i2", "i1"]),
        }
    );
    // A column's own constraints stand before the table's, whatever their kind,
    // and an index made again is the newest.
    let mixed = "CREATE TABLE t(a integer CONSTRAINT own UNIQUE, b text PRIMARY KEY, \
                 CONSTRAINT last_ UNIQUE (b, a)); CREATE INDEX i ON t(a); \
                 CREATE INDEX j ON t(b); DROP INDEX i; CREATE INDEX i ON t(a)";
    let read = planned(mixed).layout;
    assert_eq!(
        read.keys,
        [unique("own"), StoredKey::Primary, unique("last_")]
    );
    assert_eq!(read.indexes, locals(&["j", "i"]));
}

/// The names are the reader's, which are the ones a plan's `before` holds.
#[test]
fn a_constraint_with_no_name_is_listed_under_the_readers_and_a_left_out_one_is_not() {
    let mut db = database("CREATE TABLE t(a integer, b text, UNIQUE (b), CHECK (a > 0))");
    let read = baseline(db.connection(), "t", "t")
        .expect("reads")
        .expect("there");
    let pulled = crate::catalog::introspect(db.connection()).expect("reads");
    let table = &pulled.schema.tables[&TableName::new("main", "t")];
    assert_eq!(read.layout.fits(table), Ok(()));
    assert!(
        read.layout.checks[0]
            .raw()
            .starts_with("__pbps_unnamed_check_")
    );

    let left = "CREATE TABLE t(a integer, b text COLLATE NOCASE UNIQUE)";
    assert_eq!(planned(left).layout, StoredLayout::default());
}

/// Absent, empty and unreadable are three answers.
#[test]
fn no_table_has_no_order_and_one_that_is_not_read_is_an_error() {
    let mut db = database(PLAIN);
    assert_eq!(baseline(db.connection(), "u", "u").expect("reads"), None);
    let bare = baseline(db.connection(), "T", "t")
        .expect("reads")
        .expect("there");
    assert_eq!(bare.layout, StoredLayout::default());
    assert!(!bare.statistics);
    // Two constraints of one name: the reader refuses the table.
    let mut db =
        database("CREATE TABLE t(a, CONSTRAINT c CHECK (a > 0), CONSTRAINT c CHECK (a < 9))");
    let error = baseline(db.connection(), "t", "t").expect_err("unread");
    assert!(error.to_string().contains("cannot be read"), "{error}");
}

#[test]
fn an_order_that_moved_since_the_plan_is_refused_by_kind() {
    let plan = planned(ORDERED);
    assert_eq!(checked(ORDERED, &plan), Ok(()));
    for (from, to, what) in [
        (
            "CONSTRAINT u2 UNIQUE (b), CONSTRAINT u1 UNIQUE (a)",
            "CONSTRAINT u1 UNIQUE (a), CONSTRAINT u2 UNIQUE (b)",
            "its keys",
        ),
        (
            "CONSTRAINT c2 CHECK (a > 0), CONSTRAINT c1 CHECK (a < 9)",
            "CONSTRAINT c1 CHECK (a < 9), CONSTRAINT c2 CHECK (a > 0)",
            "its checks",
        ),
        (
            "CONSTRAINT f2 FOREIGN KEY (a) REFERENCES p(id), \
          CONSTRAINT f1 FOREIGN KEY (a) REFERENCES p(id)",
            "CONSTRAINT f1 FOREIGN KEY (a) REFERENCES p(id), \
          CONSTRAINT f2 FOREIGN KEY (a) REFERENCES p(id)",
            "its foreign keys",
        ),
        (
            "CREATE INDEX i2 ON t(a); CREATE INDEX i1 ON t(b)",
            "CREATE INDEX i1 ON t(b); CREATE INDEX i2 ON t(a)",
            "its indexes",
        ),
    ] {
        let moved = ORDERED.replace(from, to);
        assert_ne!(moved, ORDERED);
        let said = checked(&moved, &plan).expect_err(what);
        assert!(said.contains(what) && said.contains("plan again"), "{said}");
    }
    let swapped = ORDERED.replace(
        "CONSTRAINT u2 UNIQUE (b), CONSTRAINT u1 UNIQUE (a)",
        "CONSTRAINT u1 UNIQUE (a), CONSTRAINT u2 UNIQUE (b)",
    );
    let said = checked(&swapped, &plan).expect_err("moved");
    assert!(
        said.contains("are (`u1`, `u2`) and the plan was made for (`u2`, `u1`)"),
        "{said}"
    );
}

const ANALYZED: &str = "CREATE TABLE t(a integer, b text); CREATE INDEX i ON t(a); \
     INSERT INTO t VALUES (1, 'x'), (2, 'y'); ANALYZE";

#[test]
fn statistics_gained_or_lost_since_the_plan_are_refused() {
    let with = planned(ANALYZED);
    assert!(with.statistics);
    assert_eq!(checked(ANALYZED, &with), Ok(()));
    let never = ANALYZED.replace("; ANALYZE", "");
    let without = planned(&never);
    assert!(!without.statistics);
    assert_eq!(checked(&never, &without), Ok(()));
    let said = checked(ANALYZED, &without).expect_err("gained");
    assert!(said.contains("has statistics and had none"), "{said}");
    let said = checked(&never, &with).expect_err("lost");
    assert!(said.contains("has no statistics and had some"), "{said}");
    // Emptied of this table's rows, with the statistics table still there.
    let cleared = [ANALYZED, "; DELETE FROM sqlite_stat1"].concat();
    assert_eq!(checked(&cleared, &without), Ok(()));
    // Another table's are not this one's.
    let other = [
        &never,
        "; CREATE TABLE u(a); INSERT INTO u VALUES (1); ANALYZE u",
    ]
    .concat();
    assert_eq!(checked(&other, &without), Ok(()));
}

/// `DROP TABLE` and `ANALYZE` take the rows of the exact spelling, so those are
/// what a rebuild loses (DEC-3291.4).
#[test]
fn statistics_are_asked_under_the_exact_name_the_table_has_when_the_rebuild_runs() {
    // Left under another case of the name: not lost with the table.
    let cased = [
        ANALYZED,
        "; ALTER TABLE t RENAME TO between_; ALTER TABLE between_ RENAME TO T",
    ]
    .concat();
    let mut db = database(&cased);
    let asked = |db: &mut Fresh, runs_as: &str| {
        baseline(db.connection(), "t", runs_as)
            .expect("reads")
            .expect("there")
            .statistics
    };
    assert!(!asked(&mut db, "T"));
    assert!(asked(&mut db, "t"));
    // A table the plan renames is asked about under its new name: what stands
    // under the old one is orphaned by the rename, not by the rebuild.
    let mut db = database(ANALYZED);
    assert!(!asked(&mut db, "u"));
    // The precheck asks under the name as the database stores it, `T`,
    // whatever case the plan names the table in.
    let mut check = planned(&cased);
    check.statistics = false;
    assert_eq!(checked(&cased, &check), Ok(()));
    check.statistics = true;
    lost(&cased, &check, "has no statistics and had some");
}

/// A mark for `t` as the database made by `sql` holds it, whose plan rebuilds
/// the tables of `rebuilds`, in that order, each with those keys, and drops
/// `drops`.
fn sequenced(
    sql: &str,
    rebuilds: Vec<(&str, Vec<(ObjectLocalName, ForeignKey)>)>,
    drops: &[&str],
) -> RebuildCheck {
    let mut check = planned(sql);
    check.sequence = Some(RebuildSequence {
        rebuilds: rebuilds
            .into_iter()
            .map(|(table, foreign_keys)| WrittenTable {
                table: TableName::new("main", table),
                foreign_keys,
            })
            .collect(),
        creates: Vec::new(),
        drops: drops
            .iter()
            .map(|table| TableName::new("main", *table))
            .collect(),
        trigger_drops: Vec::new(),
        trigger_tables: Vec::new(),
    });
    check
}

/// `on_a`, `t`'s one key to `p`.
fn mine() -> Vec<(ObjectLocalName, ForeignKey)> {
    use ReferentialAction::{Cascade, NoAction};
    vec![written("k", &["a"], "p", &["id"], Cascade, NoAction)]
}

const PARENT: &str = "CREATE TABLE p(id INTEGER PRIMARY KEY); ";
const MINE: &str =
    "CREATE TABLE t(a integer REFERENCES p(id) ON DELETE CASCADE, b text, UNIQUE (a)); ";
/// A child of `p` that also follows `t`, so their order shows.
const LINKED: &str = "CREATE TABLE y(p REFERENCES p(id) ON DELETE RESTRICT, \
     t REFERENCES t(a) ON DELETE CASCADE); ";

#[test]
fn a_newer_connected_child_of_the_same_parent_is_refused_naming_both_and_why() {
    let sql = [PARENT, MINE, LINKED].concat();
    let check = sequenced(&sql, vec![("t", mine())], &[]);
    let said = checked(&sql, &check).expect_err("reordered");
    for words in [
        "`main.t` and `main.y` both have foreign keys to `p`",
        "`y` was made after `t`",
        "would change which of the two is newer",
        "does not rebuild other tables",
        "nothing was changed",
    ] {
        assert!(said.contains(words), "{words}: {said}");
    }
    // Two that act the same, with a table that follows both, or a trigger.
    let cascades = "CREATE TABLE y(p INTEGER PRIMARY KEY REFERENCES p(id) ON DELETE CASCADE); ";
    let follows = "CREATE TABLE z(t REFERENCES t(a), y REFERENCES y(p))";
    let sql = [PARENT, MINE, cascades, follows].concat();
    let check = sequenced(&sql, vec![("t", mine())], &[]);
    lost(&sql, &check, "`y` was made after `t`");
    let trigger = "CREATE TRIGGER carries AFTER DELETE ON y BEGIN SELECT 1; END";
    let sql = [PARENT, MINE, cascades, trigger].concat();
    let check = sequenced(&sql, vec![("t", mine())], &[]);
    lost(&sql, &check, "`y` was made after `t`");
}

#[test]
fn an_order_that_cannot_show_or_does_not_change_passes() {
    let passes =
        |sql: String, check: RebuildCheck| assert_eq!(checked(&sql, &check), Ok(()), "{sql}");
    let on_t = |sql: &str| sequenced(sql, vec![("t", mine())], &[]);
    // Nothing between the two tables.
    let apart = [
        PARENT,
        MINE,
        "CREATE TABLE y(p REFERENCES p(id) ON DELETE RESTRICT)",
    ]
    .concat();
    passes(apart.clone(), on_t(&apart));
    // The other made before stays before.
    let older = [PARENT, LINKED, MINE].concat();
    passes(older.clone(), on_t(&older));
    // A key that acts on nothing.
    let idle = [
        PARENT,
        MINE,
        "CREATE TABLE y(p REFERENCES p(id), t REFERENCES t(a))",
    ]
    .concat();
    passes(idle.clone(), on_t(&idle));
    // A key to another parent.
    let elsewhere = "CREATE TABLE q(id INTEGER PRIMARY KEY); \
                     CREATE TABLE y(q REFERENCES q(id) ON DELETE RESTRICT, t REFERENCES t(a))";
    let elsewhere = [PARENT, MINE, elsewhere].concat();
    passes(elsewhere.clone(), on_t(&elsewhere));
    // The plan keeps no key of `t` to the parent.
    let linked = [PARENT, MINE, LINKED].concat();
    passes(
        linked.clone(),
        sequenced(&linked, vec![("t", Vec::new())], &[]),
    );
    // The newer table goes: it has no order to keep.
    passes(
        linked.clone(),
        sequenced(&linked, vec![("t", mine())], &["Y"]),
    );
    // A later rebuild of the plan asks nothing.
    passes(linked.clone(), planned(&linked));
}

/// Asked of the order the last rebuild leaves, not of each rebuild alone.
#[test]
fn connected_tables_rebuilt_in_the_order_they_were_made_pass_and_in_the_other_are_refused() {
    use ReferentialAction::{Cascade, NoAction, Restrict};
    let theirs = || {
        vec![
            written("p", &["p"], "p", &["id"], Restrict, NoAction),
            written("t", &["t"], "t", &["a"], Cascade, NoAction),
        ]
    };
    let sql = [PARENT, MINE, LINKED].concat();
    let made = sequenced(&sql, vec![("t", mine()), ("y", theirs())], &[]);
    assert_eq!(checked(&sql, &made), Ok(()));
    let other = sequenced(&sql, vec![("y", theirs()), ("t", mine())], &[]);
    lost(&sql, &other, "`y` was made after `t`");
    let missing = sequenced(&sql, vec![("t", mine()), ("gone", Vec::new())], &[]);
    lost(
        &sql,
        &missing,
        "`main.gone`, which the database does not hold",
    );
}

/// `y`'s key to `p`, and the one by which it follows `t`.
fn theirs(follows_t: bool) -> Vec<(ObjectLocalName, ForeignKey)> {
    use ReferentialAction::{Cascade, NoAction, Restrict};
    let mut keys = vec![written("p", &["p"], "p", &["id"], Restrict, NoAction)];
    if follows_t {
        keys.push(written("t", &["t"], "t", &["a"], Cascade, NoAction));
    }
    keys
}

/// A delete on `p` can then go through `t` into `y` before `y` restricts it,
/// though nothing connected the two when the plan was made (DEC-3291.3).
#[test]
fn a_path_the_plans_rebuilds_add_between_two_children_is_a_path() {
    let apart = "CREATE TABLE y(p REFERENCES p(id) ON DELETE RESTRICT, t integer)";
    let sql = [PARENT, MINE, apart].concat();
    let rebuilds = |follows_t| vec![("y", theirs(follows_t)), ("t", mine())];
    let added = sequenced(&sql, rebuilds(true), &[]);
    lost(&sql, &added, "`y` was made after `t`");
    let without = sequenced(&sql, rebuilds(false), &[]);
    assert_eq!(checked(&sql, &without), Ok(()));
}

/// Nothing is left to show the order, so changing it changes nothing.
#[test]
fn a_path_the_plan_takes_away_between_two_children_is_no_path() {
    // By a rebuild that writes the table without the key.
    let sql = [PARENT, MINE, LINKED].concat();
    let rebuilds = |follows_t| vec![("y", theirs(follows_t)), ("t", mine())];
    let removed = sequenced(&sql, rebuilds(false), &[]);
    assert_eq!(checked(&sql, &removed), Ok(()));
    let kept = sequenced(&sql, rebuilds(true), &[]);
    lost(&sql, &kept, "`y` was made after `t`");
    // By dropping the third table that followed both.
    let sql = [
        PARENT,
        MINE,
        "CREATE TABLE y(p INTEGER PRIMARY KEY REFERENCES p(id) ON DELETE CASCADE); \
         CREATE TABLE z(t REFERENCES t(a), y REFERENCES y(p))",
    ]
    .concat();
    let dropped = sequenced(&sql, vec![("t", mine())], &["z"]);
    assert_eq!(checked(&sql, &dropped), Ok(()));
    let stays = sequenced(&sql, vec![("t", mine())], &[]);
    lost(&sql, &stays, "`y` was made after `t`");
}

/// The plan makes the table after the rebuilds, so it is in no compared pair,
/// and it is there to show their order once the plan is done.
#[test]
fn a_created_table_that_follows_both_children_connects_them() {
    use ReferentialAction::{Cascade, NoAction};
    let apart = "CREATE TABLE y(p INTEGER PRIMARY KEY REFERENCES p(id) ON DELETE CASCADE)";
    let sql = [PARENT, MINE, apart].concat();
    let creating = |keys: Vec<(ObjectLocalName, ForeignKey)>| {
        let mut check = sequenced(&sql, vec![("t", mine())], &[]);
        check.sequence.as_mut().expect("carried").creates = vec![WrittenTable {
            table: TableName::new("main", "z"),
            foreign_keys: keys,
        }];
        check
    };
    let to_t = written("t", &["t"], "t", &["a"], Cascade, NoAction);
    let to_y = written("y", &["y"], "y", &["p"], Cascade, NoAction);
    lost(
        &sql,
        &creating(vec![to_t.clone(), to_y.clone()]),
        "`y` was made after `t`",
    );
    for one in [to_t, to_y] {
        assert_eq!(checked(&sql, &creating(vec![one])), Ok(()));
    }
}

/// `y`'s rebuild keeps its key to `t` and writes its key to `p` with these
/// actions, and `t`, the older, is rebuilt after it.
fn rewritten(
    sql: &str,
    on_delete: ReferentialAction,
    on_update: ReferentialAction,
) -> RebuildCheck {
    use ReferentialAction::Cascade;
    let theirs = vec![
        written("p", &["p"], "p", &["id"], on_delete, on_update),
        written("t", &["t"], "t", &["a"], Cascade, Cascade),
    ];
    let mine = vec![written("k", &["a"], "p", &["id"], Cascade, Cascade)];
    sequenced(sql, vec![("y", theirs), ("t", mine)], &[])
}

/// `t` and `y`, where `t` does `mine` and `y` does `theirs` on `p`, and `y`
/// follows `t`.
fn reacting(mine: &str, theirs: &str) -> String {
    [
        PARENT,
        "CREATE TABLE t(a integer REFERENCES p(id) ",
        mine,
        ", b text, UNIQUE (a)); CREATE TABLE y(p REFERENCES p(id) ",
        theirs,
        ", t REFERENCES t(a) ON DELETE CASCADE ON UPDATE CASCADE)",
    ]
    .concat()
}

/// What a delete does stands while only the key's update action is edited, and
/// the other way round.
#[test]
fn an_edit_of_one_events_action_leaves_the_key_in_the_others_order_question() {
    use ReferentialAction::{Cascade, NoAction, Restrict};
    let sql = reacting("ON DELETE CASCADE", "ON DELETE RESTRICT");
    let update_edited = rewritten(&sql, Restrict, Cascade);
    lost(&sql, &update_edited, "`y` was made after `t`");
    let sql = reacting("ON UPDATE CASCADE", "ON UPDATE RESTRICT");
    let delete_edited = rewritten(&sql, Cascade, Restrict);
    lost(&sql, &delete_edited, "`y` was made after `t`");
    // `t`'s update action is edited here too, and `t`'s delete stands.
    let sql = reacting("ON DELETE CASCADE", "ON DELETE RESTRICT");
    lost(
        &sql,
        &rewritten(&sql, Restrict, NoAction),
        "`y` was made after `t`",
    );
}

#[test]
fn a_key_whose_action_on_an_event_is_edited_has_no_order_for_that_event() {
    use ReferentialAction::{Cascade, NoAction, Restrict};
    let passes = |sql: &str, check: RebuildCheck| assert_eq!(checked(sql, &check), Ok(()), "{sql}");
    let sql = reacting("ON DELETE CASCADE", "ON DELETE RESTRICT");
    passes(&sql, rewritten(&sql, NoAction, NoAction));
    // Only `y`'s delete action is edited: both keys stand for an update, and
    // neither does anything on one.
    let only_y = |on_delete| {
        let theirs = vec![
            written("p", &["p"], "p", &["id"], on_delete, NoAction),
            written("t", &["t"], "t", &["a"], Cascade, Cascade),
        ];
        sequenced(&sql, vec![("y", theirs), ("t", mine())], &[])
    };
    passes(&sql, only_y(NoAction));
    lost(&sql, &only_y(Restrict), "`y` was made after `t`");
    let sql = reacting("ON UPDATE CASCADE", "ON UPDATE RESTRICT");
    passes(&sql, rewritten(&sql, NoAction, NoAction));
    // Where both events show the order, the one left alone still does.
    let sql = reacting(
        "ON DELETE CASCADE ON UPDATE CASCADE",
        "ON DELETE RESTRICT ON UPDATE RESTRICT",
    );
    lost(
        &sql,
        &rewritten(&sql, NoAction, Restrict),
        "`y` was made after `t`",
    );
    lost(
        &sql,
        &rewritten(&sql, Restrict, NoAction),
        "`y` was made after `t`",
    );
    passes(&sql, rewritten(&sql, Cascade, Cascade));
}

/// A standing key is one the plan writes again, by name and definition or by
/// definition alone.
#[test]
fn a_composite_key_renamed_is_still_kept_and_a_changed_one_is_not() {
    use ReferentialAction::{Cascade, NoAction, Restrict};
    let sql = "CREATE TABLE p(x, y, PRIMARY KEY (x, y)); CREATE TABLE t(a integer, b text, \
               FOREIGN KEY (a, b) REFERENCES p(x, y) ON DELETE CASCADE); \
               CREATE TABLE y(a, b, FOREIGN KEY (a, b) REFERENCES P(X, y) ON DELETE RESTRICT); \
               CREATE TRIGGER carries AFTER DELETE ON y BEGIN SELECT 1; END";
    let key =
        |from: &[&str], action| vec![written("renamed", from, "P", &["X", "y"], action, NoAction)];
    let kept = sequenced(sql, vec![("t", key(&["a", "b"], Cascade))], &[]);
    lost(sql, &kept, "`y` was made after `t`");
    let changed = sequenced(sql, vec![("t", key(&["b", "a"], Cascade))], &[]);
    assert_eq!(checked(sql, &changed), Ok(()));
    let reacting = sequenced(sql, vec![("t", key(&["a", "b"], Restrict))], &[]);
    assert_eq!(checked(sql, &reacting), Ok(()));
}

/// SQLite holds the pairs of a composite key, not the order they are listed in.
#[test]
fn a_composite_key_written_with_its_pairs_in_another_order_is_still_the_standing_key() {
    use ReferentialAction::{Cascade, NoAction};
    let sql = "CREATE TABLE p(x, y, PRIMARY KEY (x, y)); CREATE TABLE t(a integer, b text, \
               FOREIGN KEY (a, b) REFERENCES p(x, y) ON DELETE CASCADE); \
               CREATE TABLE y(a, b, FOREIGN KEY (a, b) REFERENCES p(x, y) ON DELETE RESTRICT); \
               CREATE TRIGGER carries AFTER DELETE ON y BEGIN SELECT 1; END";
    let key = |from: &[&str], to: &[&str]| {
        let key = written("k", from, "p", to, Cascade, NoAction);
        sequenced(sql, vec![("t", vec![key])], &[])
    };
    // The capitals sort apart unless folded first.
    lost(
        sql,
        &key(&["B", "a"], &["y", "X"]),
        "`y` was made after `t`",
    );
    // The same columns paired otherwise are another key.
    assert_eq!(checked(sql, &key(&["a", "b"], &["y", "x"])), Ok(()));
}

/// `check`, of a plan that also drops the triggers `dropped` and creates or
/// restates one on each table of `on`.
fn with_triggers(mut check: RebuildCheck, dropped: &[&str], on: &[&str]) -> RebuildCheck {
    let sequence = check.sequence.as_mut().expect("a sequence");
    sequence.trigger_drops = dropped.iter().map(|name| (*name).to_owned()).collect();
    sequence.trigger_tables = on.iter().map(|t| TableName::new("main", *t)).collect();
    check
}

/// `t` and a newer `y` that both cascade from `p`, nothing between them.
const APART: &str = "CREATE TABLE y(p REFERENCES p(id) ON DELETE CASCADE); \
                     CREATE TABLE w(v integer); ";

/// Measured: a trigger on the newer child that reads the older one sees the
/// order, and one the plan creates is there when it is done (#3312).
#[test]
fn a_trigger_the_plan_creates_on_either_child_makes_their_order_show() {
    let sql = [PARENT, MINE, APART].concat();
    let plan = |on: &[&str]| with_triggers(sequenced(&sql, vec![("t", mine())], &[]), &[], on);
    for on in ["y", "T"] {
        let said = checked(&sql, &plan(&[on])).expect_err("shown");
        for words in ["`main.t` and `main.y`", "`y` was made after `t`"] {
            assert!(said.contains(words), "{words}: {said}");
        }
    }
    // Negative: no trigger change, or one on a table neither child reaches.
    assert_eq!(checked(&sql, &plan(&[])), Ok(()));
    assert_eq!(checked(&sql, &plan(&["w", "p"])), Ok(()));
}

/// Measured: the plan drops what connected the children and creates a trigger
/// on the cascading one that deletes the restricting row.
#[test]
fn a_trigger_the_plan_creates_shows_the_order_where_the_plan_drops_the_path() {
    let apart = "CREATE TABLE y(p REFERENCES p(id) ON DELETE RESTRICT, q integer UNIQUE); \
                 CREATE TABLE z(t REFERENCES t(a), y REFERENCES y(q))";
    let sql = [PARENT, MINE, apart].concat();
    let plan = |on: &[&str]| with_triggers(sequenced(&sql, vec![("t", mine())], &["z"]), &[], on);
    lost(&sql, &plan(&["t"]), "`y` was made after `t`");
    assert_eq!(checked(&sql, &plan(&[])), Ok(()));
}

#[test]
fn a_trigger_the_plan_drops_or_takes_with_its_table_shows_no_order() {
    let on_y = "CREATE TRIGGER Carries AFTER DELETE ON y BEGIN SELECT 1; END";
    let sql = [PARENT, MINE, APART, on_y].concat();
    let plan = |dropped: &[&str], on: &[&str]| {
        with_triggers(sequenced(&sql, vec![("t", mine())], &[]), dropped, on)
    };
    // As before: the standing trigger shows the order.
    lost(&sql, &plan(&[], &[]), "`y` was made after `t`");
    lost(&sql, &plan(&["other"], &[]), "`y` was made after `t`");
    assert_eq!(checked(&sql, &plan(&["carries"], &[])), Ok(()));
    // Dropped and made again, as a plan restates one.
    lost(&sql, &plan(&["carries"], &["y"]), "`y` was made after `t`");

    // `w` follows `t` and goes with its trigger; made again, it has none.
    let follows = "CREATE TABLE y(p REFERENCES p(id) ON DELETE CASCADE); \
                   CREATE TABLE w(t REFERENCES t(a)); \
                   CREATE TRIGGER carries AFTER DELETE ON w BEGIN SELECT 1; END";
    let sql = [PARENT, MINE, follows].concat();
    let again = |drops: &[&str]| {
        let mut check = sequenced(&sql, vec![("t", mine())], drops);
        let keys = vec![written(
            "t",
            &["t"],
            "t",
            &["a"],
            ReferentialAction::NoAction,
            ReferentialAction::NoAction,
        )];
        check.sequence.as_mut().expect("a sequence").creates = vec![WrittenTable {
            table: TableName::new("main", "w"),
            foreign_keys: keys,
        }];
        check
    };
    assert_eq!(checked(&sql, &again(&["w"])), Ok(()));
    lost(
        &sql,
        &sequenced(&sql, vec![("t", mine())], &[]),
        "`y` was made after `t`",
    );
}

/// Rows `1..=n` in the table `t`.
fn filled(n: u32) -> String {
    format!(
        "{PLAIN}; WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < {n}) \
         INSERT INTO t SELECT i, 'x' FROM n"
    )
}

fn capped(rows: u32, max_rows: u64) -> Result<(), String> {
    checked(&filled(rows), &RebuildCheck { max_rows, ..mark() })
}

/// The cap is on what the copy would write, so a table at it passes and one
/// row more does not, and the refusal says which table, how many and the cap.
#[test]
fn a_table_over_the_row_cap_is_refused_by_name_with_its_count_and_the_cap() {
    assert_eq!(capped(5, 5), Ok(()));
    assert_eq!(
        checked(
            PLAIN,
            &RebuildCheck {
                max_rows: 0,
                ..mark()
            }
        ),
        Ok(()),
        "an empty table is under any cap"
    );
    let said = capped(6, 5).expect_err("one row over");
    assert!(
        said.contains("the rebuild of `main.t`")
            && said.contains("holds 6 rows")
            && said.contains("at most 5")
            && said.contains("nothing was changed"),
        "{said}"
    );
    let said = capped(1, 0).expect_err("a cap of none");
    assert!(
        said.contains("holds 1 row ") && said.contains("at most 0"),
        "{said}"
    );
    // The count is the table's, not the bound the decision read to.
    let said = capped(250, 3).expect_err("far over");
    assert!(said.contains("holds 250 rows"), "{said}");
}

/// Negative: a cap no 64-bit count can reach never refuses, and the check does
/// not read a table that is not there as an empty one.
#[test]
fn the_row_cap_has_no_effect_where_it_cannot_be_exceeded_and_a_missing_table_is_not_empty() {
    assert_eq!(capped(5, u64::MAX), Ok(()));
    assert_eq!(capped(5, i64::MAX as u64), Ok(()));
    let mut db = database("PRAGMA foreign_keys = OFF");
    let table = TableName::new("main", "ghost");
    assert!(
        over_row_cap(db.connection(), &table, 1).is_err(),
        "a table that is not there is an error, never `no rows`"
    );
}

/// Planning asks the same function the precheck does, so a plan is never made
/// that the run would refuse for the same reason.
#[test]
fn planning_and_the_precheck_refuse_a_table_over_the_cap_in_the_same_words() {
    let mut db = database(&["PRAGMA foreign_keys = OFF; ", &filled(4)].concat());
    let table = TableName::new("main", "t");
    let planned = over_row_cap(db.connection(), &table, 3)
        .expect("reads")
        .expect("over");
    let run = precheck(
        db.connection(),
        &RebuildCheck {
            max_rows: 3,
            ..mark()
        },
    )
    .expect_err("refused")
    .to_string();
    assert!(run.contains(&planned), "{run}");
    assert_eq!(
        over_row_cap(db.connection(), &table, 4).expect("reads"),
        None
    );
}

/// Several tables from one reading give each what asking alone gives it, in the
/// order asked, and an age that follows the order the tables were made in, which
/// is the one a rebuild moves a table to the end of.
#[test]
fn several_tables_are_read_alike_and_aged_by_when_they_were_made() {
    let mut db = database(
        "CREATE TABLE old(a integer); CREATE TABLE mid(a integer, b text); \
         CREATE INDEX mid_b ON mid(b); CREATE TABLE new(a integer); \
         INSERT INTO mid VALUES (1, 'x'); ANALYZE",
    );
    let c = db.connection();
    let all = baselines(
        c,
        &[
            ("new", "new"),
            ("old", "old"),
            ("ghost", "ghost"),
            ("MID", "mid"),
        ],
    )
    .expect("reads");
    assert_eq!(all.len(), 4);
    let ages: Vec<Option<u64>> = all.iter().map(|b| b.as_ref().map(|b| b.age)).collect();
    assert_eq!(ages, [Some(2), Some(0), None, Some(1)]);
    assert!(all[3].as_ref().expect("there").statistics, "ANALYZE ran");
    for (asked, found) in [("old", &all[1]), ("mid", &all[3])] {
        assert_eq!(&baseline(c, asked, asked).expect("reads"), found, "{asked}");
    }
    // Negative: the statistics are asked under the name the rebuild runs as.
    let under_new_name = baselines(c, &[("mid", "renamed")]).expect("reads");
    assert!(!under_new_name[0].as_ref().expect("there").statistics);
}

/// One table that is not read fails the whole ask: it is never an absent one.
#[test]
fn one_table_that_is_not_read_refuses_the_whole_reading() {
    let mut db = database(
        "CREATE TABLE ok(a); \
         CREATE TABLE bad(a, CONSTRAINT c CHECK (a > 0), CONSTRAINT c CHECK (a < 9))",
    );
    let error = baselines(db.connection(), &[("ok", "ok"), ("bad", "bad")]).expect_err("unread");
    assert!(error.to_string().contains("cannot be read"), "{error}");
}

fn name(table: &str) -> TableName {
    TableName::new("main", table)
}

/// A key can bind to a table by the name the database holds it by, or by the one
/// the plan gives it (#3536): a table that is renamed has both, one that is not
/// has one, and a rename that only changes the letter case none more. A name
/// that the plan's rename takes from another table is not one: the engine
/// rewrites a key to that table with it, in a chain of any length. Negative:
/// another table's rename names nothing of this one.
#[test]
fn a_renamed_table_is_asked_under_the_name_it_has_and_the_name_it_will_have() {
    use pbps_model::{Change, PlannedChange, TableChange, Uid, UidKind};
    let rename = |from: &str, to: &str| {
        PlannedChange::new(Change::Table(TableChange::RenameTable {
            uid: Uid::derived(UidKind::Table, from, 0),
            from: name(from),
            to: name(to),
            defaults: Vec::new(),
        }))
    };
    let (src, dst, other) = (name("src"), name("dst"), name("other"));
    let changes = [rename("src", "dst"), rename("elsewhere", "other")];
    let held = Held::of(&changes);
    assert_eq!(held.names(&dst), ["src", "dst"]);
    assert_eq!(held.names(&other), ["elsewhere", "other"]);
    assert_eq!(held.names(&src), ["src"], "a name the plan does not give");
    assert_eq!(Held::of(&[]).names(&dst), ["dst"]);
    let changes = [rename("Dst", "dst")];
    assert_eq!(Held::of(&changes).names(&dst), ["Dst"]);
    // `b` goes to `c`, and `a` takes `b`: a key to `b` goes with the first.
    let changes = [rename("b", "c"), rename("a", "b")];
    let held = Held::of(&changes);
    assert_eq!(held.names(&name("b")), ["a"]);
    assert_eq!(held.names(&name("c")), ["b", "c"]);
    // A chain of three: only the last name of the chain is not taken from a table.
    let changes = [rename("c", "d"), rename("b", "c"), rename("a", "b")];
    let held = Held::of(&changes);
    assert_eq!(held.names(&name("b")), ["a"]);
    assert_eq!(held.names(&name("c")), ["b"]);
    assert_eq!(held.names(&name("d")), ["c", "d"]);
    // The plan's name maps back to the database's one link at a time.
    for (to, from) in [("b", "a"), ("c", "b"), ("d", "c")] {
        assert_eq!(held.table(&name(to)), &name(from));
    }
}

/// The keys of the database are scanned once for a rebuild, whatever the number
/// of names the table can be held under and the number of tables: one question
/// to each table (#3536). The scan finds a key to any of the names. Negative:
/// a name no key holds finds none, and the answers of one name and of two agree.
#[test]
fn a_key_scan_is_made_once_for_all_the_names_of_the_table() {
    use crate::pragma::ABOUT_ASKS;
    let counted = |others: u32| {
        let sql: String = (0..others)
            .map(|i| format!("CREATE TABLE u{i}(x integer); "))
            .collect();
        let mut db = database(
            &[
                "PRAGMA foreign_keys = OFF; CREATE TABLE t(a integer PRIMARY KEY, b text); \
                 CREATE TABLE kid(p integer REFERENCES dst); ",
                &sql,
            ]
            .concat(),
        );
        let c = db.connection();
        let ask = |names: &[&str]| {
            let before = ABOUT_ASKS.get();
            let found = moves_with_the_key(c, names).expect("reads").is_some();
            (found, ABOUT_ASKS.get() - before)
        };
        (
            ask(&["t"]),
            ask(&["t", "dst"]),
            ask(&["dst", "t"]),
            ask(&["t", "t2"]),
        )
    };
    let (small, large) = (counted(3), counted(40));
    assert_eq!(small.0, (false, 5), "a name no key holds");
    assert_eq!(small.1, (true, 5), "two names, one scan");
    assert_eq!(small.2, small.1, "the order of the names");
    assert_eq!(small.3, (false, 5));
    assert_eq!(large.1, (true, 42), "one question to each table");
    assert_eq!((large.0, large.3), ((false, 42), (false, 42)));
}

/// A key out, a key in, a key to itself and a cycle of two are no reason to
/// refuse a rebuild (DEC-2950.43): each is planned like a table with none, and
/// the measured outcome of running it is pinned in `flow_sqlite`. Negative: what
/// a table holds that a rebuild loses still refuses, key or no key.
#[test]
fn a_table_with_a_foreign_key_in_or_out_is_planned_like_one_without() {
    let mut db = database(
        "PRAGMA foreign_keys = OFF; \
         CREATE TABLE p(id integer PRIMARY KEY); \
         CREATE TABLE c(id integer, p integer CONSTRAINT to_p REFERENCES p(id)); \
         CREATE TABLE s(id integer PRIMARY KEY, up integer REFERENCES s(id)); \
         CREATE TABLE x(id integer PRIMARY KEY, y integer REFERENCES y(id)); \
         CREATE TABLE y(id integer PRIMARY KEY, x integer REFERENCES x(id)); \
         CREATE TABLE loose(a integer)",
    );
    let c = db.connection();
    for table in ["p", "c", "s", "x", "y", "loose"] {
        let layout = baseline(c, table, table)
            .expect("reads")
            .expect("there")
            .layout;
        assert_eq!(
            refusal_to_plan(c, &name(table), &layout, 10).expect("reads"),
            None,
            "{table}"
        );
    }
    // Negative: a trigger on a keyed table is no reason either: the rebuild
    // writes it again from its stored text (DEC-2950.44).
    c.execute_batch("CREATE TRIGGER t1 AFTER INSERT ON c BEGIN SELECT 1; END")
        .expect("made");
    assert_eq!(
        refusal_to_plan(c, &name("c"), &StoredLayout::default(), 10).expect("reads"),
        None
    );
    let kept = baseline(c, "c", "c")
        .expect("reads")
        .expect("there")
        .restated;
    assert!(matches!(&kept[..], [Restated { name, .. }] if name == "t1"));
}

/// Planning refuses for what the precheck refuses for, in its words; a table
/// with none of it is let through. A trigger is no reason: it is written again
/// (DEC-2950.44); an index no declaration holds still is.
#[test]
fn planning_refuses_what_the_precheck_refuses_in_the_same_words() {
    let plain = "CREATE TABLE t(a integer, b text)";
    for (sql, words) in [
        (
            "CREATE TABLE t(a integer, b text); CREATE INDEX i ON t(a)",
            "the index `i`",
        ),
        (
            "CREATE TABLE t(a integer, b text COLLATE NOCASE UNIQUE)",
            "cannot write back",
        ),
    ] {
        let mut db = database(&["PRAGMA foreign_keys = OFF; ", sql].concat());
        let table = name("t");
        let why = refusal_to_plan(db.connection(), &table, &StoredLayout::default(), 10)
            .expect("reads")
            .unwrap_or_else(|| panic!("{sql}: let through"));
        assert!(why.contains(words), "{sql}: {why}");
        let run = precheck(
            db.connection(),
            &RebuildCheck {
                layout: StoredLayout::default(),
                ..mark()
            },
        )
        .expect_err("refused")
        .to_string();
        assert!(run.contains(&why), "{sql}: {run}");
    }
    // Negative: a trigger is no reason.
    let mut db = database(
        "PRAGMA foreign_keys = OFF; CREATE TABLE t(a integer, b text); \
         CREATE TRIGGER x AFTER INSERT ON t BEGIN SELECT 1; END",
    );
    assert_eq!(
        refusal_to_plan(db.connection(), &name("t"), &StoredLayout::default(), 10).expect("reads"),
        None
    );
    // Negative: a table with an index the layout holds, and rows under the cap.
    let mut db = database(
        &[
            "PRAGMA foreign_keys = OFF; ",
            plain,
            "; CREATE INDEX i ON t(a)",
        ]
        .concat(),
    );
    let layout = baseline(db.connection(), "t", "t")
        .expect("reads")
        .expect("there")
        .layout;
    assert_eq!(
        refusal_to_plan(db.connection(), &name("t"), &layout, 10).expect("reads"),
        None
    );
    // The cap and the table that is not there are planning's too.
    let over = refusal_to_plan(db.connection(), &name("t"), &layout, 0).expect("reads");
    assert_eq!(over, None, "an empty table is under any cap");
    let mut db = database(&["PRAGMA foreign_keys = OFF; ", &filled(3)].concat());
    let over = refusal_to_plan(db.connection(), &name("t"), &StoredLayout::default(), 2)
        .expect("reads")
        .expect("over");
    assert!(over.contains("holds 3 rows"), "{over}");
    let ghost = refusal_to_plan(db.connection(), &name("ghost"), &StoredLayout::default(), 2)
        .expect("reads")
        .expect("absent");
    assert!(ghost.contains("no such table"), "{ghost}");
}

/// A key the declarations do not hold, which the reader leaves out of the model
/// (`DEFERRABLE`), does not stop its parent's rebuild: the child's text is not
/// rewritten (measured, `flow_sqlite`), so it stands as it was. Negative: an
/// implicit one is still the plan's to refuse where the parent's key moves.
#[test]
fn a_deferrable_key_to_the_table_does_not_refuse_its_rebuild() {
    let mut db = database(
        "PRAGMA foreign_keys = OFF; \
         CREATE TABLE t(a integer PRIMARY KEY); CREATE TABLE other(a integer PRIMARY KEY); \
         CREATE TABLE free(a integer PRIMARY KEY); \
         CREATE TABLE Child(p integer REFERENCES T(a) DEFERRABLE INITIALLY DEFERRED); \
         CREATE TABLE far(p integer REFERENCES other(a))",
    );
    let c = db.connection();
    let model = crate::catalog::introspect(c).expect("reads").schema;
    assert!(
        model.tables[&name("Child")].foreign_keys.is_empty(),
        "the reader leaves the deferrable key out"
    );
    for table in ["t", "free"] {
        let layout = baseline(c, table, table)
            .expect("reads")
            .expect("there")
            .layout;
        assert_eq!(
            refusal_to_plan(c, &name(table), &layout, 10).expect("reads"),
            None,
            "{table}"
        );
    }
    assert_eq!(moves_with_the_key(c, &["t"]).expect("reads"), None);
}

/// The reader reads not every table, and each holds keys as any other does: one
/// under the name of a rename's middle step, one under a name of this tool's
/// ledger, and one SQLite takes for a virtual table's shadow table by its name.
/// A rebuild of the parent is refused where the primary key changes under a key
/// that names no column, when planned and when run. Negative: a key of the same
/// table to another one stops neither.
#[test]
fn a_key_held_by_a_table_the_reader_does_not_read_refuses_the_rebuild() {
    let step = format!("{}u1", crate::names::RENAME_PREFIX);
    let shadow = "; CREATE VIRTUAL TABLE docs USING fts5(body, content='')";
    let table = "CREATE TABLE t(a integer PRIMARY KEY, b text); \
                 CREATE TABLE other(a integer PRIMARY KEY)";
    let mut changes = planned(table);
    changes.key_changes = true;
    for (child, after) in [
        (step.as_str(), ""),
        ("__pbps_state", ""),
        ("docs_content", shadow),
    ] {
        let holding = |references: &str| {
            format!("{table}; CREATE TABLE \"{child}\"(p integer REFERENCES {references}){after}")
        };
        let mut db = database(&["PRAGMA foreign_keys = OFF; ", &holding("t")].concat());
        let c = db.connection();
        assert_eq!(
            refusal_to_plan(c, &name("t"), &StoredLayout::default(), 10).expect("reads"),
            None,
            "{child}: a key is no reason to refuse"
        );
        let why = moves_with_the_key(c, &["t"])
            .expect("reads")
            .expect("a key names no column");
        assert!(
            why.contains(&format!("a foreign key of `{child}`")),
            "{child}: {why}"
        );
        lost(&holding("t"), &changes, &format!("`{child}`"));

        let mut db = database(&["PRAGMA foreign_keys = OFF; ", &holding("other(a)")].concat());
        assert_eq!(
            refusal_to_plan(db.connection(), &name("t"), &StoredLayout::default(), 10)
                .expect("reads"),
            None,
            "{child}"
        );
        assert_eq!(checked(&holding("other"), &changes), Ok(()), "{child}");
        let mut db = database(&["PRAGMA foreign_keys = OFF; ", &holding("other")].concat());
        assert_eq!(
            moves_with_the_key(db.connection(), &["t"]).expect("reads"),
            None
        );
    }
}

#[test]
fn a_catalog_that_cannot_be_read_is_an_error_when_planning() {
    let mut db = Fresh::file();
    db.connection()
        .execute_batch("CREATE TABLE t(a)")
        .expect("made");
    let holder = Connection::open(db.path(), OpenMode::ExistingOnly).expect("a second");
    holder
        .execute_batch("BEGIN EXCLUSIVE; CREATE TABLE u(a)")
        .expect("locked");
    assert!(Snapshot::read(db.connection()).is_err());
}

/// One reading answers each table with what is its own, found under its name in
/// any case: its statistics, the triggers it writes again, and a key that names
/// it. Negative: nothing of a neighbour's is answered for a free table.
#[test]
fn one_reading_answers_each_table_with_what_is_its_own() {
    let mut db = database(
        "CREATE TABLE Triggered(x); CREATE TABLE named(k integer PRIMARY KEY); \
         CREATE TABLE counted(x); CREATE TABLE free(x); \
         CREATE TABLE child(p integer REFERENCES NAMED(k) DEFERRABLE INITIALLY DEFERRED); \
         CREATE TRIGGER Kept AFTER INSERT ON TRIGGERED BEGIN SELECT 1; END; \
         CREATE INDEX counted_x ON counted(x); INSERT INTO counted VALUES (1); ANALYZE counted",
    );
    let c = db.connection();
    let tables = ["triggered", "named", "counted", "free"];
    let snapshot = Snapshot::read(c).expect("reads");
    let read = tables.map(|table| {
        snapshot
            .baseline(c, table, table)
            .expect("reads")
            .expect("there")
    });
    assert_eq!(
        read.each_ref().map(|found| found.statistics),
        [false, false, true, false]
    );
    let restated = read.each_ref().map(|found| found.restated.len());
    assert_eq!(
        restated,
        [1, 0, 0, 0],
        "the index is the model's, not restated"
    );
    assert!(
        matches!(&read[0].restated[..], [Restated { name, .. }] if name == "Kept"),
        "{:?}",
        read[0].restated
    );
    for (table, found) in tables.iter().zip(&read) {
        assert_eq!(
            snapshot
                .refusal_to_plan(c, &name(table), &found.layout, 10)
                .expect("reads"),
            None,
            "{table}: a trigger and a key to it are no reason"
        );
    }
}

/// Every question a plan asks of its candidates is answered from the one
/// reading: what appears after it is not seen, and the answers for many tables
/// are the answers for each alone.
#[test]
fn several_tables_are_answered_from_one_reading_of_the_catalog() {
    let mut db = database(
        "PRAGMA foreign_keys = OFF; CREATE TABLE A(x); CREATE TABLE b(y); CREATE TABLE c(z); \
         CREATE TRIGGER on_b AFTER INSERT ON B BEGIN SELECT 1; END",
    );
    let c = db.connection();
    let snapshot = Snapshot::read(c).expect("reads");
    let asked = |snapshot: &Snapshot, c: &Connection, table: &str| {
        let found = snapshot.baseline(c, table, table).expect("reads");
        let why = snapshot
            .refusal_to_plan(c, &name(table), &StoredLayout::default(), 10)
            .expect("reads");
        (found, why)
    };
    let together: Vec<_> = ["a", "B", "c", "ghost"]
        .map(|table| asked(&snapshot, c, table))
        .into();
    for (table, answer) in ["a", "B", "c", "ghost"].iter().zip(&together) {
        assert_eq!(
            &asked(&Snapshot::read(c).expect("reads"), c, table),
            answer,
            "{table}"
        );
    }
    assert_eq!(together[0].0.as_ref().expect("a").age, 0);
    assert_eq!(together[2].0.as_ref().expect("c").age, 2);
    assert!(
        matches!(&together[1].0.as_ref().expect("b").restated[..],
            [Restated { name, .. }] if name == "on_b"),
        "{together:?}"
    );
    assert!(together[3].0.is_none());
    c.execute_batch("CREATE TRIGGER on_c AFTER INSERT ON c BEGIN SELECT 1; END; CREATE TABLE d(w)")
        .expect("made");
    assert_eq!(asked(&snapshot, c, "c").1, None, "read once");
    assert!(
        snapshot.baseline(c, "d", "d").is_err(),
        "made after the reading: there and not read, never absent"
    );
}

/// One rebuilt table among many children of one parent changes no order: the
/// newest is rebuilt, so every pair keeps its sides. The answer is no refusal at
/// any size, and the time is printed for whoever measures the cost of asking
/// (#3311: it grew with the cube of the tables).
#[test]
fn rebuilding_the_newest_of_many_children_of_one_parent_is_no_reordering() {
    use ReferentialAction::{Cascade, NoAction};
    for n in [100_usize, 200, 400] {
        let mut sql = String::from("CREATE TABLE p(id integer PRIMARY KEY); ");
        for at in 0..n {
            sql += &format!("CREATE TABLE c{at}(p integer REFERENCES p(id) ON DELETE CASCADE); ");
        }
        let mut db = database(&["PRAGMA foreign_keys = OFF; ", &sql].concat());
        let newest = format!("c{}", n - 1);
        let sequence = RebuildSequence {
            rebuilds: vec![WrittenTable {
                table: TableName::new("main", &newest),
                foreign_keys: vec![written("k", &["p"], "p", &["id"], Cascade, NoAction)],
            }],
            creates: Vec::new(),
            drops: Vec::new(),
            trigger_drops: Vec::new(),
            trigger_tables: Vec::new(),
        };
        super::PAIRS_VISITED.set(0);
        let started = std::time::Instant::now();
        let said = super::reordered(db.connection(), &sequence, &[]).expect("reads");
        eprintln!("reordered over {n} children: {:?}", started.elapsed());
        assert_eq!(said, None, "{n} children");
        // The newest is the last table: no table is newer than it, so no pair
        // is compared, however many older ones there are.
        assert_eq!(super::PAIRS_VISITED.get(), 0, "{n} children");
    }
}

/// Rebuilding the older half of the children of one parent leaves their keys as
/// they were, so no plan is refused, and what `reordered` works out for it is
/// one answer for each table and event, however many children there are: asked
/// again in each pair it grew with the cube of them (#3311, review of #3567). A
/// count of work, not a time, so that a busy machine cannot fail it.
#[test]
fn the_kept_keys_of_each_table_are_worked_out_once_however_many_children_there_are() {
    use ReferentialAction::NoAction;
    let counts: Vec<usize> = [20_usize, 40, 80]
        .into_iter()
        .map(|n| {
            let mut sql = String::from("CREATE TABLE p(id integer PRIMARY KEY); ");
            for at in 0..n {
                sql += &format!("CREATE TABLE c{at}(p integer REFERENCES p(id)); ");
            }
            let mut db = database(&["PRAGMA foreign_keys = OFF; ", &sql].concat());
            let sequence = RebuildSequence {
                rebuilds: (0..n / 2)
                    .map(|at| WrittenTable {
                        table: TableName::new("main", format!("c{at}")),
                        foreign_keys: vec![written("k", &["p"], "p", &["id"], NoAction, NoAction)],
                    })
                    .collect(),
                creates: Vec::new(),
                drops: Vec::new(),
                trigger_drops: Vec::new(),
                trigger_tables: Vec::new(),
            };
            super::KEPT_COMPUTED.set(0);
            let said = super::reordered(db.connection(), &sequence, &[]).expect("reads");
            assert_eq!(said, None, "{n} children");
            super::KEPT_COMPUTED.get()
        })
        .collect();
    // The parent and each child, for each of the two events.
    assert_eq!(counts, [2 * 21, 2 * 41, 2 * 81]);
}

/// Children of one parent whose keys cascade are compared in every inverted
/// pair, and nothing about a pair needs more than the two tables' own answers: the
/// tables a change to one reaches are worked out once for each table, not twice
/// for each pair, which grew with the cube of the children (#3311, third review
/// of #3567). No refusal: the children do not follow one another and no trigger
/// is there. Counts of work, not times, so that a busy machine cannot fail it;
/// the time of the largest is printed for whoever measures the cost.
#[test]
fn what_one_table_reaches_is_worked_out_once_for_each_table_in_a_cascade_of_children() {
    use ReferentialAction::{Cascade, NoAction};
    let counts: Vec<(usize, usize)> = [20_usize, 40, 80]
        .into_iter()
        .map(|n| {
            let mut sql = String::from("CREATE TABLE p(id integer PRIMARY KEY); ");
            for at in 0..n {
                sql +=
                    &format!("CREATE TABLE c{at}(p integer REFERENCES p(id) ON DELETE CASCADE); ");
            }
            let mut db = database(&["PRAGMA foreign_keys = OFF; ", &sql].concat());
            let sequence = RebuildSequence {
                rebuilds: (0..n / 2)
                    .map(|at| WrittenTable {
                        table: TableName::new("main", format!("c{at}")),
                        foreign_keys: vec![written("k", &["p"], "p", &["id"], Cascade, NoAction)],
                    })
                    .collect(),
                creates: Vec::new(),
                drops: Vec::new(),
                trigger_drops: Vec::new(),
                trigger_tables: Vec::new(),
            };
            super::FOLLOWERS_COMPUTED.set(0);
            super::PAIRS_VISITED.set(0);
            let started = std::time::Instant::now();
            let said = super::reordered(db.connection(), &sequence, &[]).expect("reads");
            eprintln!(
                "reordered over {n} cascading children: {:?}",
                started.elapsed()
            );
            assert_eq!(said, None, "{n} children");
            (super::FOLLOWERS_COMPUTED.get(), super::PAIRS_VISITED.get())
        })
        .collect();
    // Each child once, however many pairs there are: every child is in a pair
    // with a key both act on, and the parent, the oldest table and not rebuilt, in
    // none, so nothing is worked out for it.
    let followed: Vec<usize> = counts.iter().map(|(followed, _)| *followed).collect();
    assert_eq!(followed, [20, 40, 80]);
    // The pairs are walked, and grow with the square: this is the shape that
    // reaches the per-pair work, not one that returns early.
    let pairs: Vec<usize> = counts.iter().map(|(_, pairs)| *pairs).collect();
    assert!(pairs.windows(2).all(|w| w[1] > 3 * w[0]), "{pairs:?}");
}

/// A plan that inverts no pair asks nothing of the tables the keys chain
/// together: rebuilding the newest of a chain of keys, or a table no key joins,
/// walks the keys for no table. A chain of N keys reaches N tables from its
/// first, so working them all out for every table was a cost of the cube of N
/// paid by a plan that compares nothing (fourth review of #3567). A count, not a
/// time; the pair that does need them is the refusal tests above.
#[test]
fn a_plan_that_inverts_no_pair_works_out_no_followers() {
    use ReferentialAction::NoAction;
    for n in [20_usize, 40, 80] {
        let chain = |first: &str| {
            let mut sql = String::from(first);
            sql += "CREATE TABLE t0(id integer PRIMARY KEY); ";
            for at in 1..n {
                sql += &format!(
                    "CREATE TABLE t{at}(id integer PRIMARY KEY, up integer REFERENCES t{}(id)); ",
                    at - 1
                );
            }
            database(&["PRAGMA foreign_keys = OFF; ", &sql].concat())
        };
        let newest = WrittenTable {
            table: TableName::new("main", format!("t{}", n - 1)),
            foreign_keys: vec![written(
                "k",
                &["up"],
                &format!("t{}", n - 2),
                &["id"],
                NoAction,
                NoAction,
            )],
        };
        let unrelated = WrittenTable {
            table: TableName::new("main", "u"),
            foreign_keys: Vec::new(),
        };
        for (first, rebuilt) in [("", newest), ("CREATE TABLE u(a integer); ", unrelated)] {
            let mut db = chain(first);
            let sequence = RebuildSequence {
                rebuilds: vec![rebuilt],
                creates: Vec::new(),
                drops: Vec::new(),
                trigger_drops: Vec::new(),
                trigger_tables: Vec::new(),
            };
            super::FOLLOWERS_COMPUTED.set(0);
            let started = std::time::Instant::now();
            let said = super::reordered(db.connection(), &sequence, &[]).expect("reads");
            eprintln!("reordered over a chain of {n}: {:?}", started.elapsed());
            assert_eq!(said, None, "{n}");
            assert_eq!(super::FOLLOWERS_COMPUTED.get(), 0, "{n}");
        }
    }
}

/// What one precheck asks the engine, counted: the catalog is read once and no
/// table is asked of `table_list` by name, so the cost of a precheck does not
/// grow with the number of tables it reads by a reading each (#3311, DEC-3311.1).
/// The one named question left is `sqlite_stat1`'s, asked once.
#[test]
fn a_precheck_reads_the_catalog_once_and_asks_no_table_by_name() {
    use crate::catalog::CATALOG_READS;
    use crate::pragma::{NAMED_TABLE_LISTS, TABLE_LISTS};
    let counted = |others: u32| {
        let sql: String = (0..others)
            .map(|i| format!("CREATE TABLE u{i}(x integer, y text); "))
            .collect();
        let mut db = database(&["PRAGMA foreign_keys = OFF; ", PLAIN, "; ", &sql].concat());
        let (reads, walks, named) = (
            CATALOG_READS.with(std::cell::Cell::get),
            TABLE_LISTS.with(std::cell::Cell::get),
            NAMED_TABLE_LISTS.with(std::cell::Cell::get),
        );
        precheck(db.connection(), &mark()).expect("passes");
        (
            CATALOG_READS.with(std::cell::Cell::get) - reads,
            TABLE_LISTS.with(std::cell::Cell::get) - walks,
            NAMED_TABLE_LISTS.with(std::cell::Cell::get) - named,
        )
    };
    let (small, large) = (counted(3), counted(40));
    assert_eq!(small.0, 1, "readings of the catalog");
    assert_eq!(small, large, "the questions do not grow with the tables");
    assert_eq!(small.2, 1, "only `sqlite_stat1` is asked by name");
}

/// A listed table that is gone when its pragmas are read is not a table with no
/// columns: it is `None`, which the reading of the catalog refuses.
#[test]
fn a_table_gone_between_its_listing_and_its_reading_is_not_read() {
    use crate::catalog::facts::{read, read_listed};
    let mut db = database("CREATE TABLE t(a integer, b text); CREATE TABLE u(x)");
    let listed = crate::pragma::tables(db.connection()).expect("lists");
    let row = listed
        .iter()
        .find(|row| {
            row.text(crate::pragma::table_list::NAME)
                .is_ok_and(|n| n == "u")
        })
        .expect("listed");
    db.connection()
        .execute_batch("DROP TABLE u")
        .expect("drops");
    assert!(
        read_listed(db.connection(), "u", row)
            .expect("reads")
            .is_none()
    );
    assert!(read(db.connection(), "u").expect("reads").is_none());
    // Negative: a table that is still there is read from the same row.
    let row = listed
        .iter()
        .find(|row| {
            row.text(crate::pragma::table_list::NAME)
                .is_ok_and(|n| n == "t")
        })
        .expect("listed");
    let facts = read_listed(db.connection(), "t", row)
        .expect("reads")
        .expect("there");
    assert_eq!(facts.columns.len(), 2);
}

/// What a precheck's reading gives for `table`, as every consumer of it asks:
/// what the model leaves out of the table, how its text declares its parts, the
/// table as the model holds it, and the two answers of the precheck.
fn answered(c: &Connection, raw: &RawCatalog, table: &str) -> String {
    let assembled = assemble_with_left_out(raw);
    let stored = raw.tables.iter().find(|t| ident::same(&t.name, table));
    let left_out: Vec<_> = assembled
        .left_out
        .iter()
        .filter(|(of, _)| ident::same(of, table))
        .collect();
    format!(
        "{left_out:?}\n{:?}\n{:?}\n{:?}\n{:?}",
        stored.and_then(|t| assembled.declared.get(&t.name)),
        stored.and_then(|t| assembled
            .pulled
            .schema
            .tables
            .get(&TableName::new("main", &t.name))),
        unrestatable_in(c, raw, &assembled, assembled.left_out.iter(), stored, table),
        layout_in(c, raw, &assembled, stored, table),
    )
}

/// Holds the scoped reading to the whole one (#3311, DEC-3311.2): for `only`,
/// or for every table the whole reading finds and one that is not there, what
/// the scoped reading of that table and its parents gives is what the whole
/// reading gives. Returns how many tables it compared. Called by `precheck`
/// and `introspect` in a test build, so every database the tests of the reader
/// and of the rebuild build is a case. A database whose whole reading fails
/// is none: an unreadable object that is no parent of the table is what the
/// scoped reading no longer reads.
pub(crate) fn scoped_agrees(c: &Connection, only: Option<&str>) -> usize {
    use crate::catalog::{CATALOG_READS, read_scoped, scope_of};
    use crate::pragma::{ABOUT_ASKS, NAMED_TABLE_LISTS, TABLE_LISTS};
    // What this asks is not what the test that called it counts.
    let before = (
        CATALOG_READS.get(),
        TABLE_LISTS.get(),
        NAMED_TABLE_LISTS.get(),
        ABOUT_ASKS.get(),
    );
    let compared = (|| {
        let Ok(whole) = read_raw(c) else { return 0 };
        let tables: Vec<String> = match only {
            Some(table) => vec![table.to_owned()],
            None => whole
                .tables
                .iter()
                .map(|t| t.name.clone())
                .chain(whole.virtuals.iter().cloned())
                .chain(whole.intermediates.iter().cloned())
                .chain(["nowhere".to_owned()])
                .collect(),
        };
        for table in &tables {
            let scoped = read_scoped(c, Some(&scope_of(c, table).expect("the parents read")))
                .expect("a scoped reading reads what the whole one reads");
            assert_eq!(
                answered(c, &whole, table),
                answered(c, &scoped, table),
                "the scoped reading of `{table}` is not the whole one"
            );
        }
        tables.len()
    })();
    CATALOG_READS.set(before.0);
    TABLE_LISTS.set(before.1);
    NAMED_TABLE_LISTS.set(before.2);
    ABOUT_ASKS.set(before.3);
    compared
}

/// The shapes of parent a table's answer could depend on, each with whether the
/// answer for the child changes when its parent is left out of the scope (so
/// that a case is not one that nothing depends on).
const PARENTS: [(&str, &str, bool); 11] = [
    (
        "a parent the model cannot hold",
        "CREATE TABLE p(a int DEFAULT foo); CREATE TABLE c(a int, CONSTRAINT f FOREIGN KEY (a) REFERENCES p(a))",
        false,
    ),
    (
        "a parent whose key the model leaves out",
        "CREATE TABLE p(a int, PRIMARY KEY (a, a)); CREATE TABLE c(x int, CONSTRAINT f FOREIGN KEY (x) REFERENCES p(a))",
        false,
    ),
    (
        "a parent named in another letter case",
        "CREATE TABLE \"PaRent\"(id integer PRIMARY KEY); CREATE TABLE c(a int REFERENCES parent)",
        true,
    ),
    (
        "a foreign key to a table that is not there",
        "CREATE TABLE c(a int, CONSTRAINT f FOREIGN KEY (a) REFERENCES nowhere(a))",
        false,
    ),
    (
        "a parent that is a view",
        "CREATE TABLE b(x); CREATE VIEW p AS SELECT x FROM b; CREATE TABLE c(a int REFERENCES p(x))",
        false,
    ),
    (
        "a parent that is a virtual table",
        "CREATE VIRTUAL TABLE p USING rtree(id, x0, x1); CREATE TABLE c(a int REFERENCES p(id))",
        false,
    ),
    (
        "a table that is its own parent",
        "CREATE TABLE c(id integer PRIMARY KEY, up int REFERENCES c)",
        false,
    ),
    (
        "a parent two levels up",
        "CREATE TABLE g(id integer PRIMARY KEY); CREATE TABLE p(id integer PRIMARY KEY, g int REFERENCES g); \
         CREATE TABLE c(a int REFERENCES p)",
        true,
    ),
    (
        "a WITHOUT ROWID parent",
        "CREATE TABLE p(a int PRIMARY KEY) WITHOUT ROWID; CREATE TABLE c(x int REFERENCES p)",
        true,
    ),
    (
        "a parent with a composite key",
        "CREATE TABLE p(a int, b int, PRIMARY KEY (a, b)); CREATE TABLE c(x int, y int, FOREIGN KEY (x, y) REFERENCES p)",
        true,
    ),
    (
        "a table of the same name attached under another schema",
        "ATTACH DATABASE ':memory:' AS o; CREATE TABLE o.p(z int); CREATE TABLE o.c(z int); \
         CREATE TABLE p(id integer PRIMARY KEY); CREATE TABLE c(a int REFERENCES p)",
        true,
    ),
];

#[test]
fn the_scoped_reading_of_a_table_gives_what_the_whole_reading_gives_for_each_shape_of_parent() {
    use crate::catalog::{read_scoped, scope_of};
    for (shape, sql, depends) in PARENTS {
        let mut db = database(sql);
        let c = db.connection();
        // The hook of `precheck` and `introspect` is the same comparison; run
        // here for every table of the case, at least the child and its parent.
        assert!(scoped_agrees(c, None) >= 2, "{shape}");
        // Negative: without its parents in the scope the child is read as a
        // table whose parent is not read, which is not what the whole reading
        // says where the answer depends on the parent.
        let whole = answered(c, &read_raw(c).expect("reads"), "c");
        let alone = read_scoped(c, Some(&["c".to_owned()])).expect("reads");
        assert_eq!(whole != answered(c, &alone, "c"), depends, "{shape}");
        let full = read_scoped(c, Some(&scope_of(c, "c").expect("scope"))).expect("reads");
        assert_eq!(whole, answered(c, &full, "c"), "{shape}");
    }
}

/// Whether a grandparent changes the answer for the table: it does not for the
/// child, and it does for the parent, so that the scope of a table is its
/// parents and not their parents (#3311, DEC-3311.2).
#[test]
fn what_a_table_is_read_as_does_not_depend_on_its_grandparent() {
    let chain = |grandparent: &str| {
        format!(
            "{grandparent}; CREATE TABLE p(id integer PRIMARY KEY, g int REFERENCES g); \
             CREATE TABLE c(a int REFERENCES p)"
        )
    };
    let read = |grandparent: &str| {
        let mut db = database(&chain(grandparent));
        let raw = read_raw(db.connection()).expect("reads");
        (
            answered(db.connection(), &raw, "c"),
            answered(db.connection(), &raw, "p"),
        )
    };
    let (kept_c, kept_p) = read("CREATE TABLE g(id integer PRIMARY KEY)");
    let (lost_c, lost_p) = read("CREATE TABLE g(id integer PRIMARY KEY, x int DEFAULT foo)");
    let (gone_c, gone_p) = read("CREATE TABLE unrelated(x int)");
    assert_eq!(
        kept_c, lost_c,
        "the child is read alike whatever the grandparent"
    );
    assert_eq!(kept_c, gone_c, "{kept_c}");
    // Negative: the parent's own answer does depend on its parent, so the
    // comparison can tell a grandparent's effect where there is one.
    assert_ne!(kept_p, gone_p);
    assert_ne!(kept_p, lost_p);
}

/// What one precheck asks the engine does not grow with the tables (#3311,
/// DEC-3311.2): the readings, the walks of the schema and the questions about
/// one named object are equal on 4 and on 41 tables, a table with a parent, one
/// that is its own and one with a missing parent among them.
#[test]
fn a_precheck_asks_the_engine_the_same_questions_whatever_the_number_of_tables() {
    use crate::catalog::CATALOG_READS;
    use crate::pragma::{ABOUT_ASKS, NAMED_TABLE_LISTS, TABLE_LISTS};
    let counted = |others: u32| {
        let sql: String = (0..others)
            .map(|i| {
                format!("CREATE TABLE u{i}(x integer PRIMARY KEY, y text REFERENCES u0(x)); CREATE INDEX i{i} ON u{i}(y); CREATE INDEX x{i} ON u{i}(lower(y)); CREATE TRIGGER g{i} AFTER INSERT ON u{i} BEGIN SELECT 1; END; ")
            })
            .collect();
        let mut db = database(
            &[
                "PRAGMA foreign_keys = OFF; ",
                OWN,
                "; CREATE TABLE own(id integer PRIMARY KEY, up int REFERENCES own); \
                 CREATE TABLE lost(a int REFERENCES nowhere); ",
                &sql,
            ]
            .concat(),
        );
        let now = || {
            (
                CATALOG_READS.get(),
                TABLE_LISTS.get(),
                NAMED_TABLE_LISTS.get(),
                ABOUT_ASKS.get(),
            )
        };
        // The table's own objects are restated and the engine's schema test is
        // asked: neither reads another table's.
        let check = RebuildCheck {
            schema_test: Some(through("t", "a")),
            ..restating(OWN)
        };
        let before = now();
        precheck(db.connection(), &check).expect("passes");
        let after = now();
        (
            after.0 - before.0,
            after.1 - before.1,
            after.2 - before.2,
            after.3 - before.3,
        )
    };
    let (small, large) = (counted(0), counted(37));
    assert_eq!(small, large, "the questions do not grow with the tables");
    assert_eq!(small.0, 1, "one reading");
    // Negative: the whole reading asks about each table, so the count would
    // grow with them; it is the scope that holds it still.
    let whole = |others: u32| {
        let sql: String = (0..others)
            .map(|i| format!("CREATE TABLE w{i}(x); "))
            .collect();
        let mut db = database(&["PRAGMA foreign_keys = OFF; ", PLAIN, "; ", &sql].concat());
        let before = ABOUT_ASKS.get();
        read_raw(db.connection()).expect("reads");
        ABOUT_ASKS.get() - before
    };
    assert!(whole(37) > whole(0));
}

/// A table the plan names that is not there is refused as it was, by the
/// scoped reading as by the whole one.
#[test]
fn a_precheck_of_a_table_the_database_does_not_have_says_so() {
    let mut db = database(
        "PRAGMA foreign_keys = OFF; CREATE TABLE other(x int); CREATE TABLE parent(id integer PRIMARY KEY)",
    );
    let error = precheck(db.connection(), &mark()).expect_err("refused");
    assert!(
        error.to_string().contains("the database has no such table"),
        "{error}"
    );
}

/// The mark a plan made from the database `sql` builds carries, restated
/// objects included.
fn restating(sql: &str) -> RebuildCheck {
    let mut db = database(&["PRAGMA foreign_keys = OFF; ", sql].concat());
    let found = baseline(db.connection(), "t", "t")
        .expect(sql)
        .expect("the table is there");
    RebuildCheck {
        layout: found.layout,
        statistics: found.statistics,
        restated: found.restated,
        ..mark()
    }
}

const OWN: &str = "CREATE TABLE t(a integer, b text); \
    CREATE INDEX i_held ON t(a); CREATE INDEX i_plain ON t(b); \
    CREATE TRIGGER tr1 AFTER INSERT ON t BEGIN SELECT 1; END; \
    CREATE TRIGGER tr2 BEFORE UPDATE OF a ON t BEGIN SELECT 2; END";

/// What a plan restates is read from the catalog by the table's own name: every
/// trigger, in the order the database made them (DEC-2950.44). Negative: the
/// indexes the model holds and another table's trigger are not in it.
#[test]
fn a_table_restates_its_triggers_in_stored_order_and_nothing_else() {
    let other = "; CREATE TABLE o(x); CREATE TRIGGER on_o AFTER INSERT ON o BEGIN SELECT 3; END";
    let mut db = database(&["PRAGMA foreign_keys = OFF; ", OWN, other].concat());
    let found = baseline(db.connection(), "t", "t")
        .expect("reads")
        .expect("there");
    let listed: Vec<&str> = found.restated.iter().map(|o| o.name.as_str()).collect();
    assert_eq!(listed, ["tr1", "tr2"]);
    assert!(found.restated[0].text.starts_with("CREATE TRIGGER tr1 "));
    // The mark that carries them is accepted by the database it was read from.
    assert_eq!(
        checked(
            &["PRAGMA foreign_keys = OFF; ", OWN].concat(),
            &restating(OWN)
        ),
        Ok(())
    );
}

/// The precheck compares the table's own triggers with the plan's, text
/// included, and refuses by name what differs: a changed text, one the plan does
/// not list, a listed one that is gone, triggers that stand in another order;
/// an index no declaration holds is refused as before. Negative: the unchanged
/// database passes.
#[test]
fn a_restated_object_that_is_not_what_the_plan_was_made_from_refuses_by_name() {
    let check = restating(OWN);
    for (change, words) in [
        (
            "DROP TRIGGER tr2; CREATE TRIGGER tr2 BEFORE UPDATE OF a ON t BEGIN SELECT 22; END",
            "the stored text of the trigger `tr2` is not the text the plan holds",
        ),
        (
            "CREATE TRIGGER tr3 AFTER DELETE ON t BEGIN SELECT 1; END",
            "the trigger `tr3` is on the table and the plan does not list it",
        ),
        (
            "CREATE INDEX i_new ON t(lower(a))",
            "the index `i_new` is not one the declarations hold, and would be gone",
        ),
        (
            "DROP TRIGGER tr1",
            "the plan lists the trigger `tr1` and the table does not have it",
        ),
        (
            "DROP TRIGGER tr1; CREATE TRIGGER tr1 AFTER INSERT ON t BEGIN SELECT 1; END",
            "the table's triggers are not in the order the plan holds them",
        ),
    ] {
        let made = [OWN, "; ", change].concat();
        lost(&made, &check, words);
    }
}

/// A plan file edited by hand carries another text than the database stores:
/// the comparison is made before anything runs, so the text never does.
/// Negative: the text as stored passes.
#[test]
fn a_hand_edited_restated_text_refuses_and_nothing_of_it_runs() {
    let mut check = restating(OWN);
    let Some(Restated { text, .. }) = check.restated.last_mut() else {
        panic!("a trigger last");
    };
    text.push_str("; DROP TABLE t");
    let mut db = database(
        &[
            "PRAGMA foreign_keys = OFF; ",
            OWN,
            "; INSERT INTO t VALUES (1, 'x')",
        ]
        .concat(),
    );
    let c = db.connection();
    let version = c.query("PRAGMA schema_version", &[]).unwrap()[0]
        .integer(0)
        .unwrap();
    let said = precheck(c, &check).expect_err("refused").to_string();
    assert!(
        said.contains("the stored text of the trigger `tr2` is not the text the plan holds"),
        "{said}"
    );
    let rows = c.query("SELECT count(*) FROM t", &[]).unwrap()[0]
        .integer(0)
        .unwrap();
    assert_eq!(rows, 1);
    assert_eq!(
        c.query("PRAGMA schema_version", &[]).unwrap()[0]
            .integer(0)
            .unwrap(),
        version
    );
    assert_eq!(
        precheck(c, &restating(OWN)).map_err(|e| e.to_string()),
        Ok(())
    );
}

/// SQLite's own schema test, asked once by the precheck of the plan's first
/// rebuild where the plan restates something: a schema the engine's test
/// refuses is refused by the object the engine names, whatever broke it and
/// whenever (the plan's earlier statement included), since the test reports one
/// error and could not judge what the rebuild writes again behind it. Not asked
/// where nothing is restated. The three ways the test does not see a gone name
/// are the engine's and are pinned here (DEC-2950.44).
#[test]
fn a_schema_the_engines_test_refuses_is_refused_by_the_object_it_names() {
    let base = "CREATE TABLE t(a integer, b text); CREATE TABLE o(x); \
                CREATE TRIGGER tr1 AFTER INSERT ON t BEGIN SELECT 1; END";
    let asked = RebuildCheck {
        schema_test: Some(through("t", "a")),
        ..restating(base)
    };
    assert_eq!(checked(base, &asked), Ok(()));
    let broken = [
        base,
        "; CREATE TRIGGER bad AFTER INSERT ON o BEGIN SELECT zz FROM t; END",
    ]
    .concat();
    let said = checked(&broken, &asked).expect_err("refused");
    assert!(
        said.contains(
            "the rebuild of `main.t`: SQLite's own schema test, asked before the rebuild, reports: "
        ) && said.contains("error in trigger bad: no such column: zz"),
        "{said}"
    );
    // Not asked, not refused.
    assert_eq!(
        checked(
            &broken,
            &RebuildCheck {
                schema_test: None,
                ..asked.clone()
            }
        ),
        Ok(())
    );
    // Broken by a statement that ran just before, as an earlier statement of the
    // plan would: the same words, which claim nothing about when it broke.
    let earlier = [
        base,
        "; CREATE TABLE gone(y); CREATE VIEW over_gone AS SELECT y FROM gone; DROP TABLE gone",
    ]
    .concat();
    let said = checked(&earlier, &asked).expect_err("refused");
    assert!(
        said.contains("reports: ") && said.contains("error in view over_gone"),
        "{said}"
    );
    // A broken view is named too.
    let view = [base, "; CREATE VIEW v AS SELECT zz FROM t"].concat();
    let said = checked(&view, &asked).expect_err("refused");
    assert!(said.contains("error in view v"), "{said}");
    // The engine does not see these: a column named only in an UPDATE's SET or
    // in UPDATE OF, and an unknown function.
    for body in [
        "CREATE TRIGGER g AFTER INSERT ON o BEGIN UPDATE t SET zz = 1; END",
        "CREATE TRIGGER g BEFORE UPDATE OF zz ON t BEGIN SELECT 1; END",
        "CREATE TRIGGER g AFTER INSERT ON o BEGIN SELECT nofn(1); END",
    ] {
        let made = [base, "; ", body].concat();
        let own = RebuildCheck {
            schema_test: Some(through("t", "a")),
            ..restating(&made)
        };
        assert_eq!(checked(&made, &own), Ok(()), "{body}");
    }
}

/// The schema test runs where nothing of it is kept: the connection holds what
/// it held (the three counters, both schema versions, the data version, the
/// stored text of every object though one spells a column another way, the
/// statistics), and a rebuild's other statements read the same (DEC-2950.44).
#[test]
fn the_schema_test_leaves_the_connection_as_it_was() {
    let sql = "CREATE TABLE t(id integer primary key, A integer, b text, CHECK (a <> 1)); \
        CREATE TABLE log(x); CREATE INDEX i1 ON t(\"A\", b); \
        CREATE TRIGGER g AFTER UPDATE OF a ON t BEGIN UPDATE log SET x = new.A; END; \
        CREATE VIEW v AS SELECT a FROM t; INSERT INTO t VALUES (1, 5, 'x'); \
        INSERT INTO log VALUES (1); INSERT INTO log VALUES (2); ANALYZE";
    let mut db = database(&["PRAGMA foreign_keys = OFF; ", sql].concat());
    let c = db.connection();
    c.execute_batch("BEGIN; INSERT INTO log VALUES (9)")
        .unwrap();
    let state = |c: &Connection| {
        let one = |sql: &str| c.query(sql, &[]).unwrap()[0].integer(0).unwrap();
        let text = |sql: &str| {
            c.query(sql, &[]).unwrap()[0]
                .optional_text(0)
                .unwrap()
                .map(str::to_owned)
        };
        (
            [
                one("SELECT last_insert_rowid()"),
                one("SELECT changes()"),
                one("SELECT total_changes()"),
                one("PRAGMA main.schema_version"),
                one("PRAGMA temp.schema_version"),
                one("PRAGMA data_version"),
                one("PRAGMA legacy_alter_table"),
                one("SELECT count(*) FROM sqlite_temp_master"),
            ],
            text("SELECT group_concat(type || name || sql, char(10)) FROM sqlite_schema"),
            text("SELECT group_concat(tbl || coalesce(idx, '') || stat, ';') FROM sqlite_stat1"),
        )
    };
    let before = state(c);
    let check = RebuildCheck {
        columns: vec!["id".into(), "A".into(), "b".into()],
        schema_test: Some(through("t", "A")),
        ..restating(sql)
    };
    assert!(!check.restated.is_empty());
    precheck(c, &check).expect("passes");
    assert_eq!(state(c), before);
    // Negative: the test does rewrite the text of what spells a column another
    // way, which is why it is not run outside a savepoint.
    c.execute_batch("ALTER TABLE t RENAME COLUMN A TO A")
        .unwrap();
    assert_ne!(state(c).1, before.1);
}

/// `legacy_alter_table` on would let a broken trigger pass the test, so the test
/// is not asked then, and that is an error and not a pass.
#[test]
fn the_schema_test_is_not_asked_while_legacy_alter_table_is_on() {
    let mut db = database("PRAGMA foreign_keys = OFF; CREATE TABLE t(a integer, b text)");
    let c = db.connection();
    let check = RebuildCheck {
        schema_test: Some(through("t", "a")),
        ..mark()
    };
    c.execute_batch("PRAGMA legacy_alter_table = ON").unwrap();
    let said = precheck(c, &check).expect_err("an error").to_string();
    assert!(said.contains("legacy_alter_table"), "{said}");
    c.execute_batch("PRAGMA legacy_alter_table = OFF").unwrap();
    assert!(precheck(c, &check).is_ok());
}

/// A trigger row of `sqlite_schema` whose text is NULL or a blob (a hand-made
/// row; a number is stored as text by the column's affinity, measured) is refused by the trigger's name where the plan reads the
/// catalog (a blob in the row-shape words of the reader, which do not name it),
/// and the precheck refuses it too; it is never read as a trigger with no text.
/// Negative: the same table with the text as it was is read.
#[test]
fn a_trigger_whose_stored_text_is_not_text_is_refused_by_name() {
    for (what, value) in [("NULL", "NULL"), ("a blob", "x'4142'")] {
        let mut db = database(
            "PRAGMA foreign_keys = OFF; CREATE TABLE t(a integer, b text); \
             CREATE TRIGGER tr1 AFTER INSERT ON t BEGIN SELECT 1; END",
        );
        let c = db.connection();
        assert_eq!(
            baseline(c, "t", "t")
                .expect(what)
                .expect("there")
                .restated
                .len(),
            1
        );
        c.execute_batch(&format!(
            "PRAGMA writable_schema = ON; UPDATE sqlite_schema SET sql = {value} \
             WHERE name = 'tr1'; PRAGMA writable_schema = OFF"
        ))
        .expect("made");
        // Planning reads the catalog, which refuses the row: by the trigger's
        // name for NULL, and with its own row-shape words for a blob.
        let said = baseline(c, "t", "t").expect_err(what).to_string();
        assert!(
            said.contains("`tr1`") || said.contains("is a blob, expected text"),
            "{what}: {said}"
        );
        // The precheck refuses it: by the trigger's name for NULL, and for a blob
        // in the row-shape words of the catalog reader, which meets it first.
        let said = precheck(c, &mark()).expect_err(what).to_string();
        assert!(
            said.contains("the trigger `tr1` has no stored text a rebuild could write again")
                || (value != "NULL" && said.contains("is a blob, expected text")),
            "{what}: {said}"
        );
    }
}

/// The column the test renames is the stored table's own first one: where the
/// plan's first column is not what the table has, the columns comparison refuses
/// first, in its own words, and the engine's "no such column" is never reported
/// as a failure of the schema. Negative: the plan's own columns are asked.
#[test]
fn the_schema_test_never_names_a_column_the_stored_table_lacks() {
    let sql = "CREATE TABLE t(a integer, b text); CREATE TRIGGER tr1 AFTER INSERT ON t BEGIN SELECT 1; END";
    let asked = RebuildCheck {
        columns: vec!["a".into(), "b".into()],
        schema_test: Some(through("t", "a")),
        ..restating(sql)
    };
    assert_eq!(checked(sql, &asked), Ok(()));
    let first_gone = RebuildCheck {
        columns: vec!["zz".into(), "b".into()],
        ..asked.clone()
    };
    let said = checked(sql, &first_gone).expect_err("refused");
    assert!(
        said.contains("its columns, in order, are (a, b) and the plan was made for (zz, b)")
            && !said.contains("schema test"),
        "{said}"
    );
    let target_gone = RebuildCheck {
        schema_test: Some(through("t", "zz")),
        ..asked
    };
    let said = checked(sql, &target_gone).expect_err("refused");
    assert!(
        said.contains("no longer holds the column `zz`") && !said.contains("no such column"),
        "{said}"
    );
}

/// A name `quoted` refuses leaves no savepoint open on the connection: the
/// names are quoted before it opens. Negative: a name it accepts leaves none
/// either.
#[test]
fn a_name_the_schema_test_cannot_quote_leaves_no_savepoint_open() {
    let mut db = database("CREATE TABLE t(a integer)");
    let c = db.connection();
    for (table, column) in [("t", "a\0b"), ("t\0", "a"), ("t", "")] {
        schema_test(c, table, column).expect_err("not quotable");
        let said = c
            .execute_batch("RELEASE pbps_schema_test")
            .expect_err("no savepoint is open")
            .to_string();
        assert!(said.contains("no such savepoint"), "{said}");
    }
    assert_eq!(schema_test(c, "t", "a").expect("asked"), None);
    assert!(c.execute_batch("RELEASE pbps_schema_test").is_err());
}

/// The engine refuses `RENAME COLUMN c TO c` for `oid`, `rowid` and `_rowid_`
/// in any case and quoting (`cannot rename from rowid alias`), whatever the table
/// holds, and for nothing else about a column or a table (measured). One pick,
/// the first column it does not refuse, serves the precheck and the emitter.
/// Negative: a name that only looks like one, and a table of no other column.
#[test]
fn the_schema_test_asks_through_a_column_the_engine_does_not_refuse() {
    use super::schema_test_column;
    for first in ["oid", "OID", "RowId", "_rowid_", "ROWID"] {
        assert_eq!(schema_test_column([first, "b", "c"]), Some("b"), "{first}");
    }
    assert_eq!(schema_test_column(["rowid2", "b"]), Some("rowid2"));
    assert_eq!(schema_test_column(["oid", "rowid", "_rowid_"]), None);
    assert_eq!(schema_test_column([]), None);

    // What the engine does, on the bundled library: each refused name is
    // refused as a statement, the picked column is not, and the schema is as it
    // was after.
    let sql = "CREATE TABLE t(oid int, b text); \
        CREATE TRIGGER tr1 AFTER INSERT ON t BEGIN SELECT new.OID; END";
    let mut db = database(&["PRAGMA foreign_keys = OFF; ", sql].concat());
    let c = db.connection();
    let before = c
        .query("SELECT group_concat(sql, char(10)) FROM sqlite_schema", &[])
        .unwrap()[0]
        .optional_text(0)
        .unwrap()
        .map(str::to_owned);
    let said = schema_test(c, "t", "oid")
        .expect("a code 1 answer")
        .expect("refused");
    assert!(said.contains("cannot rename from rowid alias"), "{said}");
    assert_eq!(schema_test(c, "t", "b").expect("asked"), None);
    let after = c
        .query("SELECT group_concat(sql, char(10)) FROM sqlite_schema", &[])
        .unwrap()[0]
        .optional_text(0)
        .unwrap()
        .map(str::to_owned);
    assert_eq!(before, after);

    // The precheck asks through the column the plan names, whichever table the
    // rebuild is of.
    let asked = RebuildCheck {
        columns: vec!["oid".into(), "b".into()],
        schema_test: Some(through("t", "b")),
        ..restating(sql)
    };
    assert_eq!(checked(sql, &asked), Ok(()));
    // Negative: the engine's own refusal of the name is what asking through
    // `oid` would have reported, as a failure of the schema.
    let through_oid = RebuildCheck {
        schema_test: Some(through("t", "oid")),
        ..asked
    };
    let said = checked(sql, &through_oid).expect_err("refused");
    assert!(said.contains("cannot rename from rowid alias"), "{said}");
}

/// The schema test is the plan's, asked through one table whichever rebuild
/// comes first: the rebuild of `u`, which holds no trigger, asks it through `t`,
/// that is rebuilt later, and the engine accepts it with the connection as it
/// was (measured). A broken trigger anywhere is refused by its name there.
/// Negative: the target named in another table that is not there is a fact.
#[test]
fn the_schema_test_is_asked_through_another_table_of_the_plan() {
    let base = "CREATE TABLE t(oid int, b text); CREATE TABLE u(x int, rowid int); \
                CREATE TRIGGER tr1 AFTER INSERT ON t BEGIN SELECT new.b; END";
    let rebuild_of_u = RebuildCheck {
        table: TableName::new("main", "u"),
        columns: vec!["x".into(), "rowid".into()],
        schema_test: Some(through("t", "b")),
        ..mark()
    };
    assert_eq!(checked(base, &rebuild_of_u), Ok(()));
    let broken = [
        base,
        "; CREATE TRIGGER bad AFTER INSERT ON t BEGIN SELECT zz FROM t; END",
    ]
    .concat();
    let said = checked(&broken, &rebuild_of_u).expect_err("refused");
    assert!(said.contains("error in trigger bad"), "{said}");
    let gone = RebuildCheck {
        schema_test: Some(through("nowhere", "b")),
        ..rebuild_of_u
    };
    let said = checked(base, &gone).expect_err("refused");
    assert!(said.contains("no longer holds the column `b`"), "{said}");
}

/// The target the plan names for the schema test: a table and a column of it.
fn through(table: &str, column: &str) -> SchemaTest {
    SchemaTest {
        table: TableName::new("main", table),
        column: column.to_owned(),
    }
}

thread_local! {
    /// How often this thread asked `sqlite_schema` for triggers.
    pub(super) static TRIGGER_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The triggers of every table are read once for a plan, in `sqlite_schema` order
/// and as stored, and each table's baseline takes its own from that reading: the
/// statements sent for N tables do not grow with N. Negative: a table with none
/// gets none, a table's name in another case finds its own, and the precheck's
/// question of the present state is still asked of one table.
#[test]
fn the_triggers_of_all_tables_are_read_once_for_a_plan() {
    let counted = |tables: u32| {
        let ddl: String = (0..tables)
            .map(|i| {
                format!(
                    "CREATE TABLE T{i}(a integer, b text); \
                     CREATE TRIGGER z{i} AFTER INSERT ON t{i} BEGIN SELECT  {i}; END; \
                     CREATE TRIGGER a{i} AFTER DELETE ON T{i} BEGIN SELECT {i}; END; "
                )
            })
            .collect();
        let mut db =
            database(&["PRAGMA foreign_keys = OFF; ", &ddl, "CREATE TABLE bare(x)"].concat());
        let c = db.connection();
        let before = TRIGGER_READS.with(std::cell::Cell::get);
        let snapshot = Snapshot::read(c).expect("reads");
        let mut found = Vec::new();
        for i in 0..tables {
            let name = format!("t{i}");
            found.push(
                snapshot
                    .baseline(c, &name, &name)
                    .expect("reads")
                    .expect("a table")
                    .restated,
            );
        }
        let bare = snapshot
            .baseline(c, "bare", "bare")
            .expect("reads")
            .expect("a table");
        assert!(bare.restated.is_empty());
        // Oldest first, and the text as stored, two spaces and all.
        let names: Vec<&str> = found[0].iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, ["z0", "a0"]);
        assert!(
            found[0][0].text.contains("SELECT  0;"),
            "{:?}",
            found[0][0].text
        );
        TRIGGER_READS.with(std::cell::Cell::get) - before
    };
    assert_eq!(counted(4), 1);
    assert_eq!(counted(41), 1);
}
