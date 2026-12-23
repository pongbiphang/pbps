//! The rehearsal's engine half against a real SQLite: the copy, the plan run on
//! it as an apply runs it, and what is asked of it afterwards.
//!
//! The statement loop and the comparison are the command line's and are driven by
//! hand here: the differ's own route makes the statements, a transaction of the
//! apply's framing runs them, and the reader reads the copy back.

use std::time::{Duration, Instant};

use pbps_db::catalog::Pulled;
use pbps_db::sqlite::Connection;
use pbps_db::{Conn, DbError, Driver};
use pbps_dialect::Statement;
use pbps_model::{ChangeSet, CheckConstraint, IdsFile, Schema};

use super::answer::{
    Backward, Before, BeforeTrigger, KindWas, Still, Told, Triggered, Written, verdict,
    verdict_of_trigger,
};
use super::{
    About, Asks, Compared, DEFAULTS_COMPILED, DEFAULTS_EVALUATED, DefaultsWritten, Detail,
    FOREIGN_KEY_CHECKS, Renamed, Resolution, SCRATCH_LIMIT, Unresolved, compare, explain_copy,
    resolution, resolution_asking, scratch, scratch_within,
};
use crate::TRANSACTION;
use crate::catalog::introspect;
use crate::dialect::Sqlite;
use crate::emit::tests::golden::{WithDefault, index};
use crate::emit::tests::{col, ids, plan, table, tn};
use crate::pragma::TABLE_LISTS;
use crate::tests::Fresh;

/// (what, the database, the declarations, the declarations' identity seeds)
type Case<'a> = (&'a str, &'a str, &'a str, &'a [(&'a str, &'a str)]);

/// A statement the engine refused: its place in the plan (from 1), its text, and
/// the engine's answer. The copy is returned too, so a test can look at what a
/// refused plan left.
#[derive(Debug)]
struct Refused {
    at: usize,
    sql: String,
    error: DbError,
    copy: Connection,
}

/// What a note or a refusal says apart from the writes it breaks: with
/// enforcement on, a key the engine cannot use makes it refuse every write of the
/// tables it names, and each of those is a line of its own, told once for a table
/// and a kind of write.
fn not_writes(lines: Vec<String>) -> Vec<String> {
    lines
        .into_iter()
        .filter(|line| {
            !["an insert into", "a delete from", "an update of"]
                .iter()
                .any(|phrase| line.starts_with(phrase))
        })
        .collect()
}

/// A rehearsal that ran to its end.
struct Ran {
    statements: Vec<Statement>,
    read_back: Pulled,
    new: Vec<String>,
}

fn declared_from(sql: &str) -> Schema {
    let mut fresh = Fresh::memory();
    fresh.connection().execute_batch(sql).expect("declared");
    introspect(fresh.connection()).expect("reads").schema
}

/// A file database made by `sql`.
fn file(sql: &str) -> Fresh {
    let mut fresh = Fresh::file();
    fresh.connection().execute_batch(sql).expect("a database");
    fresh
}

/// What the write was, as the resolution recorded it (no renames), as if the plan
/// had changed no trigger: a view's triggers are as they were.
fn answer_of(r: &Resolution, table: &str, kind: &'static str, name: Option<&str>) -> Before {
    let none = Backward::of(&Renamed::default());
    r.relations
        .answer(&none, table, r.relations.triggers_of(table), kind, name)
}

/// Runs the plan from the file's own schema to `declared` on a copy of the file,
/// as an apply runs it: one `BEGIN IMMEDIATE`, each statement, the commit.
fn rehearse(
    db: &mut Fresh,
    declared: &Schema,
    declared_ids: &IdsFile,
) -> Result<Ran, Box<Refused>> {
    let base = introspect(db.connection()).expect("reads");
    let statements = plan(
        (&base.schema, &ids(&base.schema, &[])),
        (declared, declared_ids),
        &Sqlite::default(),
    )
    .expect("plans");
    let mut copy = scratch(db.connection(), SCRATCH_LIMIT).expect("copied");
    let before = resolution(&copy).expect("asked");
    copy.execute_batch(&TRANSACTION.begin).expect("begins");
    for (index, statement) in statements.iter().enumerate() {
        if let Err(error) = copy.execute_batch(&statement.sql) {
            let _ = copy.execute_batch(&TRANSACTION.rollback);
            return Err(Box::new(Refused {
                at: index + 1,
                sql: statement.sql.clone(),
                error,
                copy,
            }));
        }
    }
    copy.execute_batch(&TRANSACTION.commit).expect("commits");
    let after = resolution(&copy).expect("asked");
    let read_back = introspect(&mut copy).expect("reads");
    Ok(Ran {
        statements,
        read_back,
        new: after.new_since(&before, &Renamed::default()),
    })
}

/// Whether the differ finds nothing left to do between the copy as read back and
/// the declarations, both under the identities their names give.
fn converged(ran: &Ran, declared: &Schema) -> bool {
    plan(
        (&ran.read_back.schema, &ids(&ran.read_back.schema, &[])),
        (declared, &ids(declared, &[])),
        &Sqlite::default(),
    )
    .expect("plans")
    .is_empty()
}

fn count(c: &Connection, sql: &str) -> i64 {
    c.query(sql, &[]).expect("query")[0]
        .integer(0)
        .expect("integer")
}

fn refusal(result: Result<Ran, Box<Refused>>) -> Box<Refused> {
    match result {
        Err(refused) => refused,
        Ok(ran) => panic!("expected the engine to refuse: {:#?}", ran.statements),
    }
}

#[test]
fn a_plan_the_engine_takes_ends_on_the_declarations_and_leaves_the_file_alone() {
    // (what, the database, the declarations, the declarations' identity seeds)
    let cases: [Case; 8] = [
        (
            "add a column",
            "CREATE TABLE t(a integer); INSERT INTO t VALUES (1)",
            "CREATE TABLE t(a integer, b text)",
            &[],
        ),
        (
            "drop a column",
            "CREATE TABLE t(a integer, b text); INSERT INTO t VALUES (1, 'x')",
            "CREATE TABLE t(a integer)",
            &[],
        ),
        (
            "add an index",
            "CREATE TABLE t(a integer); INSERT INTO t VALUES (1)",
            "CREATE TABLE t(a integer); CREATE INDEX i ON t(a)",
            &[],
        ),
        (
            "add a view",
            "CREATE TABLE t(a integer)",
            "CREATE TABLE t(a integer); CREATE VIEW v AS SELECT a FROM t",
            &[],
        ),
        (
            "rename a column with a view that follows it",
            "CREATE TABLE t(a integer, b text); CREATE VIEW v AS SELECT b FROM t",
            "CREATE TABLE t(a integer, c text); CREATE VIEW v AS SELECT c FROM t",
            &[("t.c", "t.b")],
        ),
        (
            "drop a table",
            "CREATE TABLE t(a integer); CREATE TABLE u(a integer); INSERT INTO u VALUES (1)",
            "CREATE TABLE t(a integer)",
            &[],
        ),
        (
            "add a check the rows satisfy",
            "CREATE TABLE t(a integer); INSERT INTO t VALUES (1), (2)",
            "CREATE TABLE t(a integer, CONSTRAINT k CHECK (a > 0))",
            &[],
        ),
        (
            "drop a check",
            "CREATE TABLE t(a integer, CONSTRAINT k CHECK (a > 0)); INSERT INTO t VALUES (1)",
            "CREATE TABLE t(a integer)",
            &[],
        ),
    ];
    for (what, database, declared_sql, seeds) in cases {
        let mut db = file(database);
        let before = std::fs::read(db.path()).expect("bytes");
        let declared = declared_from(declared_sql);
        let ran = rehearse(&mut db, &declared, &ids(&declared, seeds))
            .unwrap_or_else(|refused| panic!("{what}: statement {}: {}", refused.at, refused.sql));
        assert!(
            !ran.statements.is_empty(),
            "{what}: there was something to do"
        );
        assert!(converged(&ran, &declared), "{what}");
        assert!(ran.new.is_empty(), "{what}: {:?}", ran.new);
        assert_eq!(std::fs::read(db.path()).expect("bytes"), before, "{what}");

        // Negative: a plan cut short does not end there, so the comparison says something.
        let base = introspect(db.connection()).expect("reads");
        let all = plan(
            (&base.schema, &ids(&base.schema, &[])),
            (&declared, &ids(&declared, seeds)),
            &Sqlite::default(),
        )
        .expect("plans");
        let mut copy = scratch(db.connection(), SCRATCH_LIMIT).expect("copied");
        for statement in &all[..all.len() - 1] {
            copy.execute_batch(&statement.sql).expect("runs");
        }
        let partial = introspect(&mut copy).expect("reads");
        let short = Ran {
            statements: all,
            read_back: partial,
            new: Vec::new(),
        };
        assert!(!converged(&short, &declared), "{what}");
    }
}

#[test]
fn what_depends_on_the_rows_is_refused_by_the_engine_on_the_copy_and_leaves_nothing() {
    // (what, the rows that break it, rows that do not, the declarations)
    let cases = [
        (
            "a check some row violates",
            "INSERT INTO t VALUES (-1), (2)",
            "INSERT INTO t VALUES (1), (2)",
            "CREATE TABLE t(a integer, CONSTRAINT k CHECK (a > 0))",
        ),
        (
            "a column that holds a null made not null",
            "INSERT INTO t VALUES (NULL), (2)",
            "INSERT INTO t VALUES (1), (2)",
            "CREATE TABLE t(a integer NOT NULL)",
        ),
        (
            "a unique index over duplicates",
            "INSERT INTO t VALUES (1), (1)",
            "INSERT INTO t VALUES (1), (2)",
            "CREATE TABLE t(a integer); CREATE UNIQUE INDEX u ON t(a)",
        ),
    ];
    for (what, bad, good, declared_sql) in cases {
        let declared = declared_from(declared_sql);
        let declared_ids = ids(&declared, &[]);
        let mut db = file(&format!("CREATE TABLE t(a integer); {bad}"));
        let bytes = std::fs::read(db.path()).expect("bytes");
        let schema_before: i64 = count(db.connection(), "SELECT count(*) FROM sqlite_schema");
        let refused = refusal(rehearse(&mut db, &declared, &declared_ids));
        assert!(
            refused.error.to_string().contains("constraint failed"),
            "{what}: {}",
            refused.error
        );
        assert!(refused.at >= 1 && !refused.sql.is_empty(), "{what}");
        // The apply's transaction is rolled back: the copy is as it was copied, the
        // file is untouched, and no transaction is left open anywhere.
        assert!(!refused.copy.in_transaction(), "{what}");
        assert_eq!(
            count(&refused.copy, "SELECT count(*) FROM sqlite_schema"),
            schema_before,
            "{what}: the copy holds nothing of the refused plan"
        );
        assert_eq!(std::fs::read(db.path()).expect("bytes"), bytes, "{what}");

        // Negative: the same plan on rows that satisfy it is taken.
        let mut fine = file(&format!("CREATE TABLE t(a integer); {good}"));
        let ran = rehearse(&mut fine, &declared, &declared_ids)
            .unwrap_or_else(|r| panic!("{what}: statement {}: {}: {}", r.at, r.sql, r.error));
        assert!(converged(&ran, &declared), "{what}");
    }
}

#[test]
fn the_three_declarations_the_dialect_cannot_judge_are_refused_naming_the_statement() {
    let database = "CREATE TABLE t(a integer, b integer); INSERT INTO t VALUES (1, 2)";
    let base = declared_from(database);
    // A default that names a column, a check that names a column that is not
    // there, and a partial index's filter that is not deterministic.
    let default = {
        let mut declared = base.clone();
        declared.tables.insert(
            tn("y"),
            table(&[
                ("x", col("integer")),
                ("z", col("integer").with_default("(x)")),
            ]),
        );
        declared
    };
    let check = {
        let mut declared = base.clone();
        declared.tables.get_mut(&tn("t")).expect("t").checks.insert(
            "k".into(),
            CheckConstraint {
                expression: "missing > 0".into(),
            },
        );
        declared
    };
    let filter = {
        let mut declared = base.clone();
        declared
            .tables
            .get_mut(&tn("t"))
            .expect("t")
            .indexes
            .insert("i".into(), index(&["a"], false, Some("random() > 0")));
        declared
    };
    for (what, declared, statement, engine) in [
        (
            "a default naming a column",
            default,
            "CREATE TABLE",
            "is not constant",
        ),
        (
            "a check naming a missing column",
            check,
            "ADD CONSTRAINT",
            "no such column: missing",
        ),
        (
            "a non-deterministic filter",
            filter,
            "CREATE INDEX",
            "non-deterministic functions",
        ),
    ] {
        let mut db = file(database);
        let bytes = std::fs::read(db.path()).expect("bytes");
        let refused = refusal(rehearse(&mut db, &declared, &ids(&declared, &[])));
        assert!(refused.sql.contains(statement), "{what}: {}", refused.sql);
        assert!(
            refused.error.to_string().contains(engine),
            "{what}: {}",
            refused.error
        );
        assert_eq!(std::fs::read(db.path()).expect("bytes"), bytes, "{what}");
    }
    // Negative: the same three, written so the engine takes them.
    let fine = {
        let mut declared = base.clone();
        declared.tables.insert(
            tn("y"),
            table(&[
                ("x", col("integer")),
                ("z", col("integer").with_default("5")),
            ]),
        );
        let t = declared.tables.get_mut(&tn("t")).expect("t");
        t.checks.insert(
            "k".into(),
            CheckConstraint {
                expression: "a > 0".into(),
            },
        );
        t.indexes
            .insert("i".into(), index(&["a"], false, Some("a > 0")));
        declared
    };
    let mut db = file(database);
    let ran = rehearse(&mut db, &fine, &ids(&fine, &[])).unwrap_or_else(|r| {
        panic!("statement {}: {}: {}", r.at, r.sql, r.error);
    });
    assert!(converged(&ran, &fine));
}

#[test]
fn a_plan_that_replaces_a_tables_only_column_runs_and_converges() {
    // The differ adds the replacement before it drops the column (#2963), so the
    // table is never left with none.
    let mut db = file("CREATE TABLE t(a integer)");
    let declared = declared_from("CREATE TABLE t(b integer)");
    let ran = rehearse(&mut db, &declared, &ids(&declared, &[])).unwrap_or_else(|r| {
        panic!("statement {}: {}: {}", r.at, r.sql, r.error);
    });
    assert!(converged(&ran, &declared));
    // Negative: the engine's refusal of a table left with no column still stops
    // a rehearsal, at the statement and in the engine's words.
    let copy = scratch(db.connection(), SCRATCH_LIMIT).expect("copied");
    let error = copy
        .execute_batch("ALTER TABLE t DROP COLUMN a")
        .expect_err("the only column");
    assert!(
        error.to_string().contains("no other columns exist"),
        "{error}"
    );
}

#[test]
fn an_object_named_like_a_pragma_function_hides_nothing_from_the_resolution() {
    let mut db = file(
        "CREATE TABLE t(a integer); CREATE VIEW v AS SELECT a FROM t; \
         CREATE TABLE p(x PRIMARY KEY); CREATE TABLE c(y REFERENCES p(x))",
    );
    let copy = scratch(db.connection(), SCRATCH_LIMIT).expect("copied");
    let before = resolution(&copy).expect("asked");
    assert!(before.is_empty(), "{:?}", before.failing());
    // Empty namesakes answer `FROM pragma_x` with "no views, no tables, no
    // keys", under which everything resolves.
    copy.execute_batch(
        "CREATE TABLE pragma_table_list(schema, name, type); \
         CREATE TABLE pragma_table_xinfo(cid, name, dflt_value, hidden); \
         CREATE TEMP TABLE pragma_foreign_key_list(id, \"table\", \"from\", \"to\"); \
         PRAGMA foreign_keys = OFF; DROP TABLE t; DROP TABLE p; PRAGMA foreign_keys = ON",
    )
    .expect("the engine takes it");
    let after = resolution(&copy).expect("asked beside the namesakes");
    let new = not_writes(after.new_since(&before, &Renamed::default()));
    assert_eq!(new.len(), 2, "{new:?}");
    assert!(
        new.iter()
            .any(|line| line.contains("view `v`") && line.contains("no such table")),
        "{new:?}"
    );
    assert!(
        new.iter()
            .any(|line| line.contains("foreign keys of `c`") && line.contains("no such table")),
        "{new:?}"
    );
    // Negative: the namesakes are whole themselves and are no finding.
    let whole = scratch(db.connection(), SCRATCH_LIMIT).expect("copied");
    let before = resolution(&whole).expect("asked");
    whole
        .execute_batch(
            "CREATE TABLE pragma_table_list(schema, name, type); \
             CREATE VIEW pragma_table_xinfo AS SELECT 1 AS cid",
        )
        .expect("the engine takes it");
    let after = resolution(&whole).expect("asked");
    assert!(after.new_since(&before, &Renamed::default()).is_empty());
    assert!(after.is_empty(), "{:?}", after.failing());
}

#[test]
fn a_view_a_plan_leaves_broken_passes_every_statement_and_the_read_back_and_only_the_resolution_sees_it()
 {
    let mut db = file("CREATE TABLE t(a integer); CREATE VIEW v AS SELECT a FROM t");
    let mut copy = scratch(db.connection(), SCRATCH_LIMIT).expect("copied");
    let before = resolution(&copy).expect("asked");
    assert!(before.is_empty());
    copy.execute_batch("DROP TABLE t")
        .expect("the engine takes it");
    // The reader never selects from a view, so it reads what is left without a word.
    assert!(introspect(&mut copy).is_ok());
    let after = resolution(&copy).expect("asked");
    let lines = after.new_since(&before, &Renamed::default());
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(
        lines[0].contains("view `v`") && lines[0].contains("no such table"),
        "{lines:?}"
    );
}

/// What the plan's statements leave of the view `v` of `CREATE TABLE t(a, b)`,
/// asked as the apply asks it: the lines the plan is refused with, and the notes
/// told of what was already so.
fn view_after(view: &str, statements: &str) -> (Vec<String>, Vec<String>) {
    let mut db = file(&format!("CREATE TABLE t(a integer, b integer); {view}"));
    let copy = scratch(db.connection(), SCRATCH_LIMIT).expect("copied");
    let before = resolution(&copy).expect("asked");
    copy.execute_batch(statements).expect("the engine takes it");
    let after = resolution(&copy).expect("asked");
    (
        after.new_since(&before, &Renamed::default()),
        before.failing(),
    )
}

#[test]
fn a_quoted_name_a_plan_drops_from_under_a_kept_view_is_the_plans_break() {
    // The engine keeps the view's text and reads the word as a string from then
    // on, so that an ordinary compile selects from it without a word (#3187).
    let (new, _) = view_after(
        "CREATE VIEW v AS SELECT \"b\" FROM t",
        "ALTER TABLE t DROP COLUMN b",
    );
    assert_eq!(new.len(), 1, "{new:?}");
    assert!(
        new[0].starts_with("the view `v` cannot be selected from after the plan: no such column"),
        "{new:?}"
    );
    // Negative: the unquoted spelling is refused in the engine's own words, as it was.
    let (new, _) = view_after(
        "CREATE VIEW v AS SELECT b FROM t",
        // As the plan writes it: the engine refuses the drop beside this view.
        "DROP VIEW v; ALTER TABLE t DROP COLUMN b; CREATE VIEW v AS SELECT b FROM t",
    );
    assert_eq!(
        new,
        ["the view `v` cannot be selected from after the plan: no such column: b"]
    );
    // Negative: a view the plan restates without the dropped name is whole.
    let (new, _) = view_after(
        "CREATE VIEW v AS SELECT \"b\" FROM t",
        "DROP VIEW v; ALTER TABLE t DROP COLUMN b; CREATE VIEW v AS SELECT a FROM t",
    );
    assert!(new.is_empty(), "{new:?}");
}

#[test]
fn a_quoted_word_that_was_always_a_string_is_no_finding_and_no_note() {
    // It fails with double-quoted strings off before the plan and after it, and
    // is not the plan's; the view resolves for an application, so no note says
    // otherwise (DEC-3187.1).
    let view = "CREATE VIEW v AS SELECT \"zz\" AS k FROM t";
    let (new, notes) = view_after(view, "ALTER TABLE t ADD COLUMN c integer");
    assert!(new.is_empty() && notes.is_empty(), "{new:?} {notes:?}");
    // The kind of finding leaves the resolution empty, as a note-free one is.
    let mut db = file(&format!("CREATE TABLE t(a, b); {view}"));
    let copy = scratch(db.connection(), SCRATCH_LIMIT).expect("copied");
    assert!(resolution(&copy).expect("asked").is_empty());
}

#[test]
fn what_failed_before_the_plan_ran_is_not_the_plans_fault_whatever_the_words() {
    // A view that is already broken, a default calling a function that does not
    // exist, and a foreign key to a column that is no key: all three exist in the
    // file the plan starts from.
    let mut db = file(
        "CREATE VIEW v AS SELECT zz FROM nope; \
         CREATE TABLE d(a DEFAULT (nosuchfn())); \
         CREATE TABLE p(x); CREATE TABLE c(y REFERENCES p(x))",
    );
    let copy = scratch(db.connection(), SCRATCH_LIMIT).expect("copied");
    let before = resolution(&copy).expect("asked");
    assert!(!before.is_empty());
    // A plan that touches none of them: nothing is new.
    copy.execute_batch("CREATE TABLE z(a)").expect("runs");
    let after = resolution(&copy).expect("asked");
    assert!(
        after.new_since(&before, &Renamed::default()).is_empty(),
        "{:?}",
        after.new_since(&before, &Renamed::default())
    );
    // A view already broken that fails in other words after is not the plan's:
    // it did not work before the plan either, and the engine's words are not
    // compared (#3016). The note from before the plan names it.
    copy.execute_batch("CREATE TABLE nope(a)").expect("runs");
    let reworded = resolution(&copy).expect("asked");
    assert!(
        reworded
            .failing()
            .iter()
            .any(|l| l.contains("no such column"))
    );
    assert!(
        reworded.new_since(&before, &Renamed::default()).is_empty(),
        "{:?}",
        reworded.new_since(&before, &Renamed::default())
    );
    let noted = before.failing();
    assert!(
        noted
            .iter()
            .any(|l| l.contains("view `v`") && l.contains("no such table")),
        "{noted:?}"
    );
    assert!(
        noted.iter().any(|l| l.contains("default `d.a`")),
        "{noted:?}"
    );
    // Negative: a new default of the same kind is the plan's.
    copy.execute_batch("CREATE TABLE e(a DEFAULT (nosuchfn()))")
        .expect("runs");
    let grown = resolution(&copy)
        .expect("asked")
        .new_since(&before, &Renamed::default());
    assert!(grown.iter().any(|line| line.contains("`e.a`")), "{grown:?}");
    assert!(
        !grown.iter().any(|line| line.contains("`d.a`")),
        "{grown:?}"
    );
}

#[test]
fn what_failed_before_a_rename_is_not_new_under_the_new_name() {
    // Orphan rows and a default that fail already; the plan renames the parent,
    // the child, and the table and the column with the default. (A trigger that
    // does not compile is not here: the engine refuses a rename beside one.)
    let mut db = file(
        "CREATE TABLE p(x PRIMARY KEY); CREATE TABLE c(y REFERENCES p(x)); \
         CREATE TABLE d(a DEFAULT (nosuchfn()))",
    );
    db.connection()
        .execute_batch("PRAGMA foreign_keys = OFF; INSERT INTO c VALUES (7), (8)")
        .expect("orphans");
    let copy = scratch(db.connection(), SCRATCH_LIMIT).expect("copied");
    let before = resolution(&copy).expect("asked");
    assert!(!before.is_empty());
    copy.execute_batch(
        "ALTER TABLE p RENAME TO P2; ALTER TABLE c RENAME TO c2; \
         ALTER TABLE d RENAME TO d2; ALTER TABLE d2 RENAME COLUMN a TO b",
    )
    .expect("the renames");
    let after = resolution(&copy).expect("asked");
    let renamed = Renamed {
        tables: vec![
            ("p".into(), "p2".into()),
            ("C".into(), "c2".into()),
            ("d".into(), "d2".into()),
        ],
        columns: vec![("d2".into(), "a".into(), "b".into())],
    };
    let new = after.new_since(&before, &renamed);
    assert!(new.is_empty(), "{new:?}");
    // Negative: without the plan's renames every one of them reads as new, and
    // a rename the plan did not make does not excuse a finding.
    let unknown = after.new_since(&before, &Renamed::default());
    let findings = before.found.len() + before.relations.failures().count();
    assert_eq!(unknown.len(), findings, "{unknown:?}");
    let other = Renamed {
        tables: vec![("p".into(), "elsewhere".into())],
        columns: Vec::new(),
    };
    assert!(!after.new_since(&before, &other).is_empty());
    // And rows added under the new names are still counted, the old ones not.
    copy.execute_batch("PRAGMA foreign_keys = OFF; INSERT INTO c2 VALUES (9)")
        .expect("one more");
    let grown = resolution(&copy)
        .expect("asked")
        .new_since(&before, &renamed);
    assert_eq!(grown.len(), 1, "{grown:?}");
    assert!(grown[0].starts_with("1 more row(s)"), "{grown:?}");
}

#[test]
fn the_renames_of_a_plan_are_read_from_its_changes() {
    let from = declared_from("CREATE TABLE t(a integer)");
    let to = declared_from("CREATE TABLE u(b integer)");
    let base_ids = ids(&from, &[]);
    let hints = pbps_model::Hints::default();
    // The same identities under new names: a table rename and a column rename.
    let to_ids = ids(&to, &[("u", "t"), ("u.b", "t.a")]);
    let plan = pbps_diff::diff(
        pbps_diff::Side {
            schema: &from,
            ids: &base_ids,
        },
        pbps_diff::Side {
            schema: &to,
            ids: &to_ids,
        },
        &Sqlite::default(),
        &hints,
    )
    .expect("plans");
    let renamed = Renamed::of(&plan);
    assert_eq!(renamed.tables, vec![("t".to_owned(), "u".to_owned())]);
    assert_eq!(
        renamed.columns,
        vec![("u".to_owned(), "a".to_owned(), "b".to_owned())]
    );
    // Negative: a plan that renames nothing names nothing.
    assert_eq!(
        Renamed::of(&pbps_model::ChangeSet {
            changes: Vec::new()
        }),
        Renamed::default()
    );
}

#[test]
fn orphan_rows_of_another_key_to_the_same_parent_are_new_though_as_many() {
    // Two rows have no parent by `y`. The plan's result has a key over `z`
    // instead, with two orphan rows of its own: as many, and not the same.
    let mut db = file(
        "CREATE TABLE p(x PRIMARY KEY, w UNIQUE); \
         CREATE TABLE c(y REFERENCES p(x), z)",
    );
    db.connection()
        .execute_batch(
            "PRAGMA foreign_keys = OFF; INSERT INTO p VALUES (1, 1); \
             INSERT INTO c VALUES (7, 1), (8, 1)",
        )
        .expect("orphans by y");
    let copy = scratch(db.connection(), SCRATCH_LIMIT).expect("copied");
    let before = resolution(&copy).expect("asked");
    copy.execute_batch(
        "PRAGMA foreign_keys = OFF; \
         CREATE TABLE c_new(y, z REFERENCES p(w)); \
         INSERT INTO c_new SELECT 1, 5 FROM c; DROP TABLE c; \
         ALTER TABLE c_new RENAME TO c",
    )
    .expect("the other key");
    let after = resolution(&copy).expect("asked");
    let new = after.new_since(&before, &Renamed::default());
    assert_eq!(new.len(), 1, "{new:?}");
    assert!(new[0].starts_with("2 more row(s)"), "{new:?}");
    assert!(new[0].contains("c(z) -> p(w)"), "{new:?}");
    // Negative: the same key with the same rows is not new, and a key that
    // names no parent column is its own, apart from one that names it.
    assert!(before.new_since(&before, &Renamed::default()).is_empty());
    assert_eq!(before.found.len(), 1);
    assert_eq!(before.found[0].name, "c(y) -> p(x)");
}

#[test]
fn a_key_that_could_not_be_checked_before_a_rename_is_not_the_plans_after_it() {
    // The child references a column that is no key, so its keys cannot be
    // checked; the engine's sentence quotes the parent's name.
    let mut db = file("CREATE TABLE p(x, w); CREATE TABLE c(y REFERENCES p(w))");
    let copy = scratch(db.connection(), SCRATCH_LIMIT).expect("copied");
    let before = resolution(&copy).expect("asked");
    let was = not_writes(before.failing());
    assert_eq!(was.len(), 1, "{was:?}");
    copy.execute_batch("ALTER TABLE p RENAME TO p2")
        .expect("the rename");
    let after = resolution(&copy).expect("asked");
    let now = not_writes(after.failing());
    assert_eq!(now.len(), 1, "{now:?}");
    assert_ne!(was, now, "the sentence follows the name, which is the case");
    let renamed = Renamed {
        tables: vec![("p".into(), "p2".into())],
        columns: Vec::new(),
    };
    assert!(after.new_since(&before, &renamed).is_empty());
    // Negative: a key that could be checked before and cannot after is the
    // plan's, in the engine's words.
    let mut fine = file("CREATE TABLE p(x, w UNIQUE); CREATE TABLE c(y REFERENCES p(w))");
    let copy = scratch(fine.connection(), SCRATCH_LIMIT).expect("copied");
    let before = resolution(&copy).expect("asked");
    assert!(before.is_empty());
    copy.execute_batch(
        "PRAGMA foreign_keys = OFF; CREATE TABLE p_new(x, w); DROP TABLE p; \
         ALTER TABLE p_new RENAME TO p",
    )
    .expect("the key's parent column is no key now");
    let broke = resolution(&copy)
        .expect("asked")
        .new_since(&before, &Renamed::default());
    assert_eq!(broke.len(), 1, "{broke:?}");
    assert!(broke[0].contains("foreign keys of `c`"), "{broke:?}");
    assert!(broke[0].contains("mismatch"), "{broke:?}");
}

#[test]
fn a_view_is_asked_only_the_writes_it_has_a_trigger_for() {
    // A delete trigger alone: an insert into the view is refused as a write to
    // a view, which is no fault of a trigger and no finding.
    let mut db = file(
        "CREATE TABLE t(a integer); CREATE TABLE u(a integer); \
         CREATE VIEW v AS SELECT a FROM t; \
         CREATE TRIGGER \"insert\" /* UPDATE */ INSTEAD OF DELETE ON v BEGIN \
         DELETE FROM u WHERE a = old.a; END",
    );
    let copy = scratch(db.connection(), SCRATCH_LIMIT).expect("copied");
    let found = resolution(&copy).expect("asked");
    assert!(found.is_empty(), "{:?}", found.failing());
    // Negative: the kind it has is asked, and a trigger that names what is
    // gone is found there.
    copy.execute_batch("DROP TABLE u; CREATE TABLE u(b integer)")
        .expect("the trigger's column is gone");
    let broken = resolution(&copy).expect("asked").failing();
    assert_eq!(broken.len(), 1, "{broken:?}");
    assert!(broken[0].contains("trigger `insert` on `v`"), "{broken:?}");
    // Negative: where the view itself does not resolve its trigger cannot be
    // asked, and the finding is the view's.
    copy.execute_batch("DROP TABLE t; CREATE TABLE t(b integer)")
        .expect("the view's column is gone");
    let broken = resolution(&copy).expect("asked").failing();
    assert!(
        broken
            .iter()
            .any(|line| line.contains("view `v` does not resolve"))
            && !broken.iter().any(|line| line.contains("trigger `insert`")),
        "{broken:?}"
    );
}

#[test]
fn a_broken_view_whose_trigger_spells_it_in_another_case_is_a_finding_and_not_an_error() {
    let mut db = file(
        "CREATE TABLE t(a integer); CREATE VIEW v AS SELECT a FROM t; \
         CREATE TRIGGER g INSTEAD OF UPDATE ON V BEGIN SELECT 1; END",
    );
    let copy = scratch(db.connection(), SCRATCH_LIMIT).expect("copied");
    assert!(resolution(&copy).expect("asked").is_empty());
    copy.execute_batch("DROP TABLE t")
        .expect("the view is broken");
    // The view is the finding; its columns cannot be read, and are not asked.
    let found = resolution(&copy)
        .expect("a finding, not an error")
        .failing();
    assert!(
        found.iter().any(|line| line.contains("view `v`")),
        "{found:?}"
    );
}

#[test]
fn the_event_of_a_trigger_is_read_from_its_head_only() {
    for (sql, event) in [
        (
            "CREATE TRIGGER g AFTER INSERT ON t BEGIN DELETE FROM t; END",
            Some("insert"),
        ),
        (
            "create trigger g instead of update of a on v begin select 1; end",
            Some("update"),
        ),
        (
            "CREATE TRIGGER \"delete\" /* INSERT */ -- update\n BEFORE DELETE ON t BEGIN SELECT 1; END",
            Some("delete"),
        ),
        (
            "CREATE TRIGGER [update] DELETE ON t BEGIN SELECT 1; END",
            Some("delete"),
        ),
        (
            "CREATE TRIGGER g INSTEAD OF \u{feff}UPDATE ON v BEGIN INSERT INTO t VALUES (1); END",
            Some("update"),
        ),
        // Negative: nothing in the head that names an event, whatever the body
        // says, and a longer word is not one.
        ("CREATE TRIGGER g", None),
        ("CREATE TRIGGER inserted ON t", None),
        (
            "CREATE TRIGGER g AFTER TRUNCATE ON t BEGIN INSERT INTO t VALUES (1); END",
            None,
        ),
    ] {
        let head = super::stored_head("g", Some(sql));
        assert_eq!(head.map(|head| head.event), event, "{sql}");
    }
}

/// The write asked of a view is the one its trigger's head names, with a U+FEFF
/// before the event as with a space: a word of the body is not it.
#[test]
fn a_view_is_asked_the_event_of_the_head_and_not_a_word_of_the_body() {
    const SETUP: &str = "CREATE TABLE t(a); CREATE VIEW v AS SELECT a FROM t";
    for head in [
        "INSTEAD OF \u{feff}UPDATE OF a ON v",
        "INSTEAD OF \u{feff}UPDATE OF a \u{feff}ON v",
        "INSTEAD OF \u{feff}DELETE ON v",
    ] {
        let working = format!("CREATE TRIGGER g {head} BEGIN INSERT INTO t VALUES (1); END");
        let found = broke(SETUP, &working);
        assert!(found.is_empty(), "{working:?}: {found:?}");
    }
    // The write the head names is compiled: a broken body is a finding of it.
    let found = broke(
        SETUP,
        "CREATE TRIGGER g INSTEAD OF \u{feff}UPDATE ON v BEGIN INSERT INTO gone VALUES (1); END",
    );
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(found[0].contains("the trigger `g` on `v`"), "{found:?}");
}

/// Of a view with a trigger whose head is not read, no write is guessed, and no
/// finding is made. **What this pins changed with #3379 (DEC-3379.1)**: it pinned
/// that the writes the unread trigger might serve were recorded as unknown. They
/// are an answer of their own: the engine refused the insert and the delete, and
/// nothing shows whose refusal it is, so they are `RefusedUnattributed`; the
/// update the trigger does serve compiles. The trigger itself stays unknown by its
/// name.
#[test]
fn a_view_trigger_whose_head_is_not_read_asks_no_write_on_a_guess() {
    let mut db = file(
        "CREATE TABLE t(a); CREATE VIEW v AS SELECT a FROM t; \
         CREATE TRIGGER g INSTEAD OF UPDATE ON v BEGIN INSERT INTO t VALUES (1); END",
    );
    unread_heads(&mut db, &["g"]);
    let c = db.connection();
    c.execute_batch("EXPLAIN UPDATE v SET a = 1")
        .expect("the engine still has the trigger");
    let found = resolution(c).expect("asked");
    assert!(found.failing().is_empty(), "{:?}", found.failing());
    // What the engine refused is no failure, and with a head unread it is not the
    // view's own either; what the unread trigger serves compiled.
    let was = |kind, name| answer_of(&found, "v", kind, name);
    assert_eq!(
        was("insert", None),
        Before::Was(Written::RefusedUnattributed)
    );
    assert_eq!(
        was("delete", None),
        Before::Was(Written::RefusedUnattributed)
    );
    // A trigger the reader cannot parse served it, and which one cannot be said:
    // neither there nor gone.
    assert_eq!(was("update", Some("a")), Before::Served(Still::Unknown));
    // It is unknown as a trigger, whatever write it is for.
    assert_eq!(
        trigger_of(&found, "v", "g"),
        BeforeTrigger::Was(Triggered::Unknown)
    );
}

#[test]
fn a_parent_that_is_gone_is_found_though_the_child_has_no_row() {
    let mut db = file("CREATE TABLE p(x PRIMARY KEY); CREATE TABLE c(y REFERENCES p(x))");
    let copy = scratch(db.connection(), SCRATCH_LIMIT).expect("copied");
    let before = resolution(&copy).expect("asked");
    assert!(before.is_empty(), "{:?}", before.failing());
    // Enforcement is on, as an apply has it; off only for the drop, which stands
    // for a statement of a plan.
    copy.execute_batch("PRAGMA foreign_keys = OFF; DROP TABLE p; PRAGMA foreign_keys = ON")
        .expect("the engine takes it");
    let after = resolution(&copy).expect("asked");
    let new = not_writes(after.new_since(&before, &Renamed::default()));
    assert_eq!(new.len(), 1, "{new:?}");
    assert!(new[0].contains("foreign keys of `c`"), "{new:?}");
    assert!(new[0].contains("no such table"), "{new:?}");
    // The engine agrees at the next insert.
    assert!(copy.execute_batch("INSERT INTO c VALUES (1)").is_err());
    // Negative: an empty child whose parent stands, and a table with no key,
    // are no findings; and a NOT NULL column without a default does not make
    // the compiled write one.
    let mut fine = file(
        "CREATE TABLE p(x PRIMARY KEY); CREATE TABLE c(y NOT NULL REFERENCES p(x)); \
         CREATE TABLE lone(z NOT NULL)",
    );
    let copy = scratch(fine.connection(), SCRATCH_LIMIT).expect("copied");
    let found = resolution(&copy).expect("asked");
    assert!(found.is_empty(), "{:?}", found.failing());
}

#[test]
fn a_write_that_never_compiled_is_not_new_when_the_plan_takes_an_orphaned_key_away() {
    // The default never evaluated, and one of two keys has an orphan row. The
    // plan drops that key: nothing it left behind is broken that was not.
    let mut db = file(
        "CREATE TABLE p(x PRIMARY KEY); CREATE TABLE q(x PRIMARY KEY); \
         CREATE TABLE c(d DEFAULT (missing()), a REFERENCES p(x), b REFERENCES q(x))",
    );
    db.connection()
        .execute_batch(
            "PRAGMA foreign_keys = OFF; INSERT INTO q VALUES (1); \
             INSERT INTO c VALUES (0, 7, 1); PRAGMA foreign_keys = ON",
        )
        .expect("an orphan by a");
    let copy = scratch(db.connection(), SCRATCH_LIMIT).expect("copied");
    let before = resolution(&copy).expect("asked");
    let was = before.failing();
    assert!(was.iter().any(|l| l.contains("1 row(s)")), "{was:?}");
    assert!(
        was.iter().any(|l| l.contains("foreign keys `c`")),
        "{was:?}"
    );
    copy.execute_batch(
        "PRAGMA foreign_keys = OFF; \
         CREATE TABLE c_new(d DEFAULT (missing()), a, b REFERENCES q(x)); \
         INSERT INTO c_new SELECT d, a, b FROM c; DROP TABLE c; \
         ALTER TABLE c_new RENAME TO c; PRAGMA foreign_keys = ON",
    )
    .expect("the orphaned key is gone");
    let after = resolution(&copy).expect("asked");
    let new = after.new_since(&before, &Renamed::default());
    assert!(new.is_empty(), "{new:?}");
    // Negative: the write is still a finding of its own, before and after.
    assert!(
        after
            .failing()
            .iter()
            .any(|l| l.contains("foreign keys `c`"))
    );
}

#[test]
fn a_write_that_never_compiled_is_not_new_when_the_plan_takes_an_uncheckable_key_away() {
    // The check itself fails (the parent column is no key), and the default
    // never evaluated. The plan drops the key: the write is not newly broken.
    let mut db = file(
        "CREATE TABLE p(x); CREATE TABLE q(x PRIMARY KEY); \
         CREATE TABLE c(d DEFAULT (missing()), a, b REFERENCES q(x), \
         CONSTRAINT fk_bad FOREIGN KEY(a) REFERENCES p(x))",
    );
    let copy = scratch(db.connection(), SCRATCH_LIMIT).expect("copied");
    let before = resolution(&copy).expect("asked");
    let was = before.failing();
    assert!(
        was.iter().any(|l| l.contains("foreign keys `c`")),
        "{was:?}"
    );
    assert!(
        was.iter().any(|l| l.contains("foreign keys `c`")),
        "{was:?}"
    );
    copy.execute_batch(
        "PRAGMA foreign_keys = OFF; \
         CREATE TABLE c_new(d DEFAULT (missing()), a, b REFERENCES q(x)); \
         DROP TABLE c; ALTER TABLE c_new RENAME TO c; PRAGMA foreign_keys = ON",
    )
    .expect("the uncheckable key is gone");
    let after = resolution(&copy).expect("asked");
    let new = after.new_since(&before, &Renamed::default());
    assert!(new.is_empty(), "{new:?}");
    // Negative: a key the plan makes uncheckable is still new.
    copy.execute_batch(
        "PRAGMA foreign_keys = OFF; CREATE TABLE e(a REFERENCES p(x)); \
         PRAGMA foreign_keys = ON",
    )
    .expect("a key to a column that is no key");
    let later = resolution(&copy).expect("asked");
    let new = later.new_since(&after, &Renamed::default());
    assert!(new.iter().any(|l| l.contains("`e`")), "{new:?}");
}

#[test]
fn rows_an_uncheckable_key_hid_are_not_new_when_the_plan_takes_that_key_away() {
    // The check of `c` fails for `fk_bad`, so the orphan row of the key to `q`
    // is counted by nobody. The plan drops `fk_bad` and the row is seen.
    let mut db = file(
        "CREATE TABLE p(x); CREATE TABLE q(x PRIMARY KEY); \
         CREATE TABLE c(a, b REFERENCES q(x), CONSTRAINT fk_bad FOREIGN KEY(a) REFERENCES p(x)); \
         CREATE TABLE d(b REFERENCES q(x))",
    );
    db.connection()
        .execute_batch(
            "PRAGMA foreign_keys = OFF; INSERT INTO c VALUES (NULL, 7); \
             PRAGMA foreign_keys = ON",
        )
        .expect("an orphan the check cannot reach");
    let copy = scratch(db.connection(), SCRATCH_LIMIT).expect("copied");
    let before = resolution(&copy).expect("asked");
    assert_eq!(
        not_writes(before.failing()).len(),
        1,
        "{:?}",
        before.failing()
    );
    assert!(!before.is_empty());
    copy.execute_batch(
        "PRAGMA foreign_keys = OFF; CREATE TABLE c_new(a, b REFERENCES q(x)); \
         INSERT INTO c_new SELECT a, b FROM c; DROP TABLE c; \
         ALTER TABLE c_new RENAME TO c; INSERT INTO d VALUES (9); PRAGMA foreign_keys = ON",
    )
    .expect("the uncheckable key is gone, and another table gains an orphan");
    let after = resolution(&copy).expect("asked");
    let new = not_writes(after.new_since(&before, &Renamed::default()));
    // Negative: the unknown about `c` excuses nothing about `d`.
    assert_eq!(new.len(), 1, "{new:?}");
    assert!(new[0].contains("`d(b) -> q(x)`"), "{new:?}");
    let noted = after.not_compared(&before, &Renamed::default());
    assert_eq!(noted.len(), 1, "{noted:?}");
    assert!(
        noted[0].contains("1 row(s)") && noted[0].contains("`c(b) -> q(x)`"),
        "{noted:?}"
    );
    // Negative: with a check that passed before, the same row is the plan's.
    let clean = Resolution::default();
    assert_eq!(after.new_since(&clean, &Renamed::default()).len(), 2);
}

#[test]
fn an_update_a_broken_view_could_not_be_asked_is_not_new_when_the_plan_mends_the_view() {
    let mut db = file(
        "CREATE TABLE t(a); CREATE VIEW v AS SELECT a FROM t; \
         CREATE TRIGGER g INSTEAD OF UPDATE ON v BEGIN INSERT INTO gone VALUES (1); END",
    );
    db.connection()
        .execute_batch(
            "PRAGMA writable_schema = ON; \
             UPDATE sqlite_schema SET sql = 'CREATE VIEW v AS SELECT a FROM nowhere' \
             WHERE name = 'v'; PRAGMA writable_schema = RESET",
        )
        .expect("a view over a table that is not there");
    let copy = scratch(db.connection(), SCRATCH_LIMIT).expect("copied");
    let before = resolution(&copy).expect("asked");
    let was = before.failing();
    assert!(was.iter().all(|l| !l.contains("trigger")), "{was:?}");
    copy.execute_batch("CREATE TABLE nowhere(a)")
        .expect("mended");
    let after = resolution(&copy).expect("asked");
    assert!(after.failing().iter().any(|l| l.contains("trigger")));
    let new = after.new_since(&before, &Renamed::default());
    assert!(new.is_empty(), "{new:?}");
    assert_eq!(after.not_compared(&before, &Renamed::default()).len(), 1);
    // Negative: asked and clean before, the same trigger is the plan's.
    let new = after.new_since(&Resolution::default(), &Renamed::default());
    assert_eq!(new.len(), 1, "{new:?}");
}

#[test]
fn foreign_key_rows_count_only_the_ones_the_plan_added() {
    let rows = |n: u64| {
        resolved(vec![Unresolved {
            what: "foreign key",
            name: "c -> p".into(),
            about: vec![About::Table("c".into()), About::Table("p".into())],
            detail: Detail::Rows(n),
        }])
    };
    assert!(rows(2).new_since(&rows(2), &Renamed::default()).is_empty());
    assert!(
        rows(1).new_since(&rows(2), &Renamed::default()).is_empty(),
        "fewer is not worse"
    );
    let more = rows(5).new_since(&rows(2), &Renamed::default());
    assert_eq!(more.len(), 1);
    assert!(more[0].starts_with("3 more row(s)"), "{more:?}");
    let fresh = rows(4).new_since(&Resolution::default(), &Renamed::default());
    assert!(fresh[0].starts_with("4 more row(s)"), "{fresh:?}");
}

#[test]
fn the_orphan_rows_a_file_already_had_are_found_on_the_copy_and_are_not_the_plans() {
    let mut db = file("CREATE TABLE p(x PRIMARY KEY); CREATE TABLE c(y REFERENCES p(x))");
    db.connection()
        .execute_batch(
            "PRAGMA foreign_keys = OFF; INSERT INTO c VALUES (9); PRAGMA foreign_keys = ON",
        )
        .expect("an orphan the file already had");
    let copy = scratch(db.connection(), SCRATCH_LIMIT).expect("copied");
    let before = resolution(&copy).expect("asked");
    assert!(!before.is_empty());
    assert!(
        resolution(&copy)
            .expect("asked")
            .new_since(&before, &Renamed::default())
            .is_empty()
    );
}

#[test]
fn a_database_over_the_limit_is_refused_in_the_rehearsals_words_with_the_way_out() {
    let mut db = file("CREATE TABLE t(a integer); INSERT INTO t VALUES (1)");
    let size = db.connection().size().expect("size");
    let bytes = std::fs::read(db.path()).expect("bytes");
    let refused = scratch(db.connection(), size - 1).expect_err("over the limit");
    let DbError::Refused(message) = &refused else {
        panic!("expected a refusal: {refused:?}");
    };
    let library = db.connection().version().expect("version").to_string();
    assert!(message.contains(&format!("SQLite {library}")), "{message}");
    assert!(
        message.contains("in memory") && message.contains("MiB"),
        "{message}"
    );
    assert!(message.contains("`--no-rehearse`"), "{message}");
    // The size was read first: this is the over-the-limit sentence and not the one
    // for a database that grew during the copy.
    assert!(message.contains("a copy may be"), "{message}");
    assert!(!message.contains("grew"), "{message}");
    assert_eq!(std::fs::read(db.path()).expect("bytes"), bytes);
    // Negative: at the limit it is copied.
    assert!(scratch(db.connection(), size).is_ok());
}

#[test]
fn a_busy_database_is_the_busy_code_with_a_sentence_and_never_a_hang() {
    let mut db = file("CREATE TABLE t(a integer)");
    let c = db.connection();
    c.execute_batch("BEGIN IMMEDIATE")
        .expect("this connection writes");
    let wait = Duration::from_millis(150);
    let started = Instant::now();
    let error = scratch_within(c, SCRATCH_LIMIT, wait).expect_err("busy");
    assert!(started.elapsed() >= wait);
    assert!(started.elapsed() < Duration::from_secs(60));
    assert_eq!(error.server_error_code().as_deref(), Some("5"), "{error}");
    let sentence = error.to_string();
    assert!(
        sentence.contains("write transaction") && sentence.contains("`--no-rehearse`"),
        "{sentence}"
    );
    c.execute_batch("ROLLBACK").expect("ended");
    // Negative: free, it is copied.
    assert!(scratch_within(c, SCRATCH_LIMIT, wait).is_ok());
}

#[test]
fn the_source_connection_is_exactly_as_it_was_after_a_rehearsal_and_a_refusal() {
    let mut db = file("CREATE TABLE t(a integer); INSERT INTO t VALUES (1)");
    let path = db.path().to_path_buf();
    let listing = |dir: &std::path::Path| {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .expect("a directory")
            .map(|e| e.expect("entry").file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    };
    let files = listing(path.parent().expect("a directory"));
    let bytes = std::fs::read(&path).expect("bytes");
    let c = db.connection();
    c.set_busy_timeout(Duration::from_millis(1234))
        .expect("set");
    scratch(c, SCRATCH_LIMIT).expect("copied");
    scratch(c, 1).expect_err("refused");
    assert_eq!(count(c, "PRAGMA busy_timeout"), 1234);
    assert_eq!(count(c, "SELECT foreign_keys FROM pragma_foreign_keys"), 1);
    assert_eq!(
        count(
            c,
            "SELECT legacy_alter_table FROM pragma_legacy_alter_table"
        ),
        0
    );
    assert!(!c.in_transaction());
    assert_eq!(std::fs::read(&path).expect("bytes"), bytes);
    assert_eq!(listing(path.parent().expect("a directory")), files);
}

#[test]
fn the_copy_holds_the_ledger_as_the_file_does_and_nothing_of_it_is_the_files() {
    use crate::state::{ensure_tables, lock, lock_holder};
    let mut db = Fresh::file();
    let path = db.path().to_path_buf();
    ensure_tables(db.connection()).expect("a ledger");
    let held = lock(db.connection(), "me [host h, pid 1]").expect("locked");
    let files = std::fs::read_dir(path.parent().expect("a directory"))
        .expect("a directory")
        .count();
    let copy = scratch(db.connection(), SCRATCH_LIMIT).expect("copied");
    // The tables and the lock row are in the copy, because the pages are.
    assert_eq!(
        count(
            &copy,
            "SELECT count(*) FROM sqlite_schema WHERE name LIKE '__pbps_%' AND type = 'table'"
        ),
        3
    );
    assert!(lock_holder(&copy).expect("read").is_some());
    // But the copy has no sidecar and made none, and dropping it frees nothing of
    // the file's: the lock is still held, and a second connection is still refused.
    assert_eq!(
        std::fs::read_dir(path.parent().expect("a directory"))
            .expect("a directory")
            .count(),
        files
    );
    drop(copy);
    let other = Connection::open(&path, pbps_db::sqlite::OpenMode::ExistingOnly).expect("opens");
    assert!(lock(&other, "you [host h, pid 2]").is_err());
    drop(held);
}

#[test]
fn a_rename_leaves_no_spelling_difference_because_the_differ_drops_and_recreates_what_names_the_column()
 {
    // The measurement of 2.4 of the plan. After `RENAME COLUMN` the engine writes
    // the new name quoted into every text that named the old one, so a rename on
    // its own leaves `"c" <> ''` where the declarations say `c <> ''`.
    let database = "CREATE TABLE t(a integer, b text, CONSTRAINT k CHECK (b <> '')); \
                    CREATE INDEX i ON t(a) WHERE b > ''; \
                    CREATE VIEW v AS SELECT a, b FROM t WHERE b > ''";
    let declared = declared_from(
        "CREATE TABLE t(a integer, c text, CONSTRAINT k CHECK (c <> '')); \
         CREATE INDEX i ON t(a) WHERE c > ''; CREATE VIEW v AS SELECT a, c FROM t WHERE c > ''",
    );
    let seeds = [("t.c", "t.b")];
    let mut db = file(database);
    let mut copy = scratch(db.connection(), SCRATCH_LIMIT).expect("copied");
    copy.execute_batch("ALTER TABLE main.\"t\" RENAME COLUMN \"b\" TO \"c\"")
        .expect("a bare rename");
    let stored: String = copy
        .query(
            "SELECT sql FROM sqlite_schema WHERE name = 'k' OR name = 't'",
            &[],
        )
        .expect("query")[0]
        .text(0)
        .expect("text")
        .to_owned();
    assert!(
        stored.contains("\"c\" <> ''"),
        "the engine quotes the rewritten name: {stored}"
    );
    let bare = Ran {
        statements: Vec::new(),
        read_back: introspect(&mut copy).expect("reads"),
        new: Vec::new(),
    };
    assert!(
        !converged(&bare, &declared),
        "a rename alone is a spelling difference the differ sees"
    );
    // The plan the differ makes tears down what names the column before the rename
    // and writes it again, as declared, after it, so nothing is left to see.
    let ran = rehearse(&mut db, &declared, &ids(&declared, &seeds)).unwrap_or_else(|r| {
        panic!("statement {}: {}: {}", r.at, r.sql, r.error);
    });
    let sql: Vec<&str> = ran.statements.iter().map(|s| s.sql.as_str()).collect();
    let at = |needle: &str| sql.iter().position(|s| s.contains(needle)).expect(needle);
    assert!(
        at("DROP CONSTRAINT \"k\"") < at("RENAME COLUMN"),
        "{sql:#?}"
    );
    assert!(at("DROP INDEX") < at("RENAME COLUMN"), "{sql:#?}");
    assert!(
        at("RENAME COLUMN") < at("ADD CONSTRAINT \"k\" CHECK (c <> '')"),
        "{sql:#?}"
    );
    assert!(at("RENAME COLUMN") < at("CREATE VIEW"), "{sql:#?}");
    assert!(converged(&ran, &declared), "{sql:#?}");
    assert!(ran.new.is_empty(), "{:?}", ran.new);
}

#[test]
fn a_copy_that_failed_is_told_as_a_database_that_grew_or_one_that_stayed_busy() {
    let what = "the rehearsal runs the plan on a copy";
    let wait = Duration::from_millis(1500);
    let grew = explain_copy(DbError::Refused("x".into()), what, 1 << 20, wait);
    let DbError::Refused(message) = &grew else {
        panic!("expected a refusal: {grew:?}");
    };
    assert!(
        message.contains("grew past 1.0 MiB") && message.contains("`--no-rehearse`"),
        "{message}"
    );
    let busy = DbError::Driver {
        message: "database is locked".into(),
        code: Some("5".into()),
        diagnostic: None,
    };
    let told = explain_copy(busy, what, 1 << 20, wait);
    assert_eq!(
        told.server_error_code().as_deref(),
        Some("5"),
        "the code survives"
    );
    assert!(told.to_string().contains("1.5 s") && told.to_string().contains("`--no-rehearse`"));
    // Negative: any other failure is the engine's own.
    let other = DbError::BadRow("unreadable".into());
    assert!(matches!(
        explain_copy(other, what, 1 << 20, wait),
        DbError::BadRow(_)
    ));
}

#[test]
fn a_writer_that_leaves_is_waited_for_and_not_refused() {
    use std::sync::mpsc;
    let mut db = file("CREATE TABLE t(a integer)");
    let path = db.path().to_path_buf();
    let (held, told) = mpsc::channel();
    let writer = std::thread::spawn(move || {
        let second =
            Connection::open(&path, pbps_db::sqlite::OpenMode::ExistingOnly).expect("opens");
        second.execute_batch("BEGIN EXCLUSIVE").expect("held");
        held.send(()).expect("told");
        std::thread::sleep(Duration::from_millis(200));
        second.execute_batch("ROLLBACK").expect("released");
    });
    told.recv().expect("the writer holds the lock");
    // A wait far longer than the writer stays, so it is outlasted however loaded
    // the machine is; this connection's own wait is zero and is put back.
    let copy = scratch_within(db.connection(), SCRATCH_LIMIT, Duration::from_secs(60));
    assert!(copy.is_ok(), "{:?}", copy.err());
    assert_eq!(count(db.connection(), "PRAGMA busy_timeout"), 0);
    writer.join().expect("the writer ended");
}

/// The reader reads around triggers, and every statement takes a plan that
/// leaves one naming what is gone. Asked with the same text before and after a
/// schema change, as a rehearsal asks.
#[test]
fn a_trigger_a_plan_leaves_broken_is_found_by_compiling_a_write_and_never_running_one() {
    let mut db = file(
        "CREATE TABLE t(a integer, b integer GENERATED ALWAYS AS (a + 1)); \
         CREATE TABLE gone(x); CREATE TABLE kept(x); \
         CREATE VIEW v AS SELECT a FROM t; \
         CREATE TRIGGER on_insert AFTER INSERT ON t BEGIN INSERT INTO gone VALUES (new.a); END; \
         CREATE TRIGGER on_update AFTER UPDATE OF a ON t BEGIN INSERT INTO kept VALUES (new.a); END; \
         CREATE TRIGGER on_view INSTEAD OF DELETE ON v BEGIN DELETE FROM gone; END; \
         INSERT INTO kept VALUES (7)",
    );
    let copy = scratch(db.connection(), SCRATCH_LIMIT).expect("copied");
    let before = resolution(&copy).expect("asked");
    // A view takes no insert or update without a trigger for it: that fails
    // before the plan too, in the same words, and is not the plan's.
    copy.execute_batch("DROP TABLE gone")
        .expect("the engine takes it");
    let after = resolution(&copy).expect("asked");
    let lines = after.new_since(&before, &Renamed::default());
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert!(
        lines[0].contains("the trigger `on_insert` on `t`")
            && lines[0].contains("no such table: main.gone"),
        "{lines:?}"
    );
    assert!(
        lines[1].contains("the trigger `on_view` on `v`"),
        "{lines:?}"
    );
    // Nothing was written by the asking: no row in `t`, and `kept` as it was.
    assert_eq!(count(&copy, "SELECT count(*) FROM t"), 0);
    assert_eq!(count(&copy, "SELECT count(*) FROM kept"), 1);
    // Negative: a plan that leaves every trigger whole reports nothing.
    let whole = scratch(db.connection(), SCRATCH_LIMIT).expect("copied");
    let before = resolution(&whole).expect("asked");
    whole
        .execute_batch("CREATE TABLE other(x)")
        .expect("harmless");
    assert!(
        resolution(&whole)
            .expect("asked")
            .new_since(&before, &Renamed::default())
            .is_empty()
    );
}

/// One answer for the whole database would hide a second table's unusable key
/// behind a first that the file already had.
#[test]
fn a_key_the_engine_cannot_check_is_found_table_by_table() {
    let mut db = file("CREATE TABLE p(k, z); CREATE TABLE a_old(r REFERENCES p(z))");
    let copy = scratch(db.connection(), SCRATCH_LIMIT).expect("copied");
    let before = resolution(&copy).expect("asked");
    assert!(!before.is_empty(), "the file's own unusable key is seen");
    copy.execute_batch("CREATE TABLE b_new(r REFERENCES p(z))")
        .expect("the engine takes it");
    let lines = not_writes(
        resolution(&copy)
            .expect("asked")
            .new_since(&before, &Renamed::default()),
    );
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(
        lines[0].contains("foreign keys of `b_new`") && lines[0].contains("mismatch"),
        "{lines:?}"
    );
    // Negative: a table with a usable key adds nothing.
    let before = resolution(&copy).expect("asked");
    copy.execute_batch("CREATE TABLE q(k PRIMARY KEY); CREATE TABLE c_fine(r REFERENCES q(k))")
        .expect("the engine takes it");
    assert!(
        resolution(&copy)
            .expect("asked")
            .new_since(&before, &Renamed::default())
            .is_empty()
    );
}

/// The size is read before the copy, and a database that is busy for that read
/// is told with the same way out as one that is busy for the copy.
#[test]
fn a_database_busy_for_the_size_read_gets_the_sentence_and_the_way_out_too() {
    let mut db = file("CREATE TABLE t(a integer)");
    let path = db.path().to_path_buf();
    let other = Connection::open(&path, pbps_db::sqlite::OpenMode::ExistingOnly).expect("a second");
    other
        .execute_batch("BEGIN EXCLUSIVE")
        .expect("held by another connection");
    let error = scratch_within(db.connection(), SCRATCH_LIMIT, Duration::from_millis(150))
        .expect_err("busy");
    let sentence = error.to_string();
    assert!(
        sentence.contains("stayed busy") && sentence.contains("`--no-rehearse`"),
        "{sentence}"
    );
    other.execute_batch("ROLLBACK").expect("ended");
    // Negative: free, it is copied.
    assert!(scratch_within(db.connection(), SCRATCH_LIMIT, Duration::from_millis(150)).is_ok());
}

/// A trigger made again after a change, still saying what the change removed:
/// SQLite creates it, and the resolution says so, a column of `UPDATE OF` among
/// them (#3017).
#[test]
fn the_resolution_reports_a_trigger_made_again_with_a_stale_name() {
    const SETUP: &str = "CREATE TABLE t(a, b); CREATE TABLE u(x); \
         CREATE TRIGGER g AFTER INSERT ON u BEGIN SELECT 1; END";
    for (change, made_again, said) in [
        (
            "ALTER TABLE t RENAME COLUMN b TO d",
            "AFTER INSERT ON u BEGIN SELECT b FROM t; END",
            Some("no such column: b"),
        ),
        (
            "ALTER TABLE t RENAME COLUMN b TO d",
            "AFTER INSERT ON t WHEN new.b BEGIN SELECT 1; END",
            Some("no such column: new.b"),
        ),
        (
            "ALTER TABLE t RENAME TO t2",
            "AFTER INSERT ON u BEGIN UPDATE t SET a = 1; END",
            Some("no such table: main.t"),
        ),
        (
            "ALTER TABLE t DROP COLUMN b",
            "AFTER INSERT ON u BEGIN UPDATE t SET b = 1; END",
            Some("no such column: b"),
        ),
        (
            "ALTER TABLE t DROP COLUMN b",
            "AFTER UPDATE OF b ON t BEGIN SELECT 1; END",
            Some("it is `UPDATE OF b` and `t` has no such column"),
        ),
        // Negative: a trigger that names nothing removed.
        (
            "ALTER TABLE t DROP COLUMN b",
            "AFTER INSERT ON u BEGIN SELECT a FROM t; END",
            None,
        ),
    ] {
        let mut db = file(SETUP);
        let c = db.connection();
        let before = super::resolution(c).expect("before");
        c.execute_batch(&format!(
            "DROP TRIGGER g; {change}; CREATE TRIGGER g {made_again}"
        ))
        .unwrap_or_else(|e| panic!("{made_again}: {e}"));
        let new = super::resolution(c)
            .expect("after")
            .new_since(&before, &super::Renamed::default());
        match said {
            Some(said) => assert!(
                !new.is_empty() && new.iter().all(|line| line.contains(said)),
                "{made_again}: {new:?}"
            ),
            None => assert!(new.is_empty(), "{made_again}: {new:?}"),
        }
    }
}

/// What [`compare`] says of `body`, run on a file made by `setup` as a rebuild
/// runs it: foreign keys off, "before" and the verdict inside the transaction.
fn judged(setup: &str, body: &str) -> Compared {
    let db = file(setup);
    let mut conn =
        Conn::create(Driver::Sqlite, db.path().to_str().expect("UTF-8")).expect("the file opens");
    let mut guard = conn
        .begin_without_foreign_keys(&TRANSACTION)
        .expect("begins");
    let c = guard.conn().sqlite().expect("SQLite");
    let before = resolution(c).expect("before");
    c.execute_batch(body)
        .unwrap_or_else(|e| panic!("{body}: {e}"));
    let compared = compare(
        c,
        &before,
        &ChangeSet {
            changes: Vec::new(),
        },
    )
    .expect("after");
    guard.rollback().expect("rolls back");
    compared
}

/// Documented limits of [`compare`], pinned: a change that closes one changes
/// this test.
#[test]
fn documented_limits_of_compare_what_each_setting_of_enforcement_leaves_unsaid() {
    const KEY_ON_U: &str = "CREATE TABLE p(id integer PRIMARY KEY, u integer, n integer);
        CREATE UNIQUE INDEX pu ON p(u)";
    let gone = format!(
        "{KEY_ON_U}; CREATE TABLE c(a integer REFERENCES gone(id), b integer REFERENCES p(u))"
    );
    let mismatched =
        format!("{KEY_ON_U}; CREATE TABLE c(a integer REFERENCES p(n), b integer REFERENCES p(u))");
    for (setup, body, said_off, said_on) in [
        // A parent gone from under a child with no rows.
        (
            "CREATE TABLE p(id integer PRIMARY KEY); CREATE TABLE c(p REFERENCES p)",
            "DROP TABLE p",
            None,
            Some("foreign keys of `c`"),
        ),
        // A write that reaches such a child through a trigger.
        (
            "CREATE TABLE c(p integer REFERENCES gone(id)); CREATE TABLE t(x)",
            "CREATE TRIGGER g AFTER INSERT ON t BEGIN INSERT INTO c(p) VALUES (NULL); END",
            None,
            Some("the trigger `g` on `t`"),
        ),
        // A key broken beside one that had already failed: findings are
        // compared by table. A parent already gone is such a failure only with
        // enforcement on, and a mismatch with either setting.
        (
            gone.as_str(),
            "DROP INDEX pu",
            Some("foreign key mismatch"),
            None,
        ),
        (mismatched.as_str(), "DROP INDEX pu", None, None),
    ] {
        let said = |compared: &Compared, expected: Option<&str>| {
            let broken = not_writes(compared.broken.clone());
            match expected {
                Some(expected) => broken.len() == 1 && broken[0].contains(expected),
                None => broken.is_empty(),
            }
        };
        let off = judged(setup, body);
        assert!(said(&off, said_off), "{setup}; {body}: {off:?}");

        let mut db = file(setup);
        let c = db.connection();
        let before = resolution(c).expect("before");
        c.execute_batch(body)
            .unwrap_or_else(|e| panic!("{body}: {e}"));
        let nothing = ChangeSet {
            changes: Vec::new(),
        };
        let on = compare(c, &before, &nothing).expect("after");
        assert!(said(&on, said_on), "{setup}; {body}: {on:?}");
    }
}

#[test]
fn an_orphaned_child_is_reported_though_its_parent_checks_clean() {
    const SETUP: &str = "CREATE TABLE p(id integer PRIMARY KEY);
        CREATE TABLE c(p integer REFERENCES p(id));
        INSERT INTO p VALUES (1), (2); INSERT INTO c VALUES (1), (2)";
    const LOSE: &str = "DELETE FROM p WHERE id = 2";
    let broken = judged(SETUP, LOSE).broken;
    assert_eq!(broken.len(), 1, "{broken:?}");
    assert!(broken[0].starts_with("1 more row(s)"), "{broken:?}");
    assert!(broken[0].contains("c(p)"), "{broken:?}");

    // The parent's own check is empty with that row orphaned: it says nothing
    // about the keys that name it.
    let mut db = file(SETUP);
    let c = db.connection();
    c.execute_batch(&format!("PRAGMA foreign_keys = OFF; {LOSE}"))
        .expect("orphaned");
    let check = |table: &str| {
        c.query(&format!("PRAGMA main.foreign_key_check({table})"), &[])
            .expect("checked")
            .len()
    };
    assert_eq!((check("p"), check("c")), (0, 1));

    // Negative: unchanged data reports nothing, and an orphan from before is
    // named as already there and not charged.
    assert_eq!(judged(SETUP, "SELECT 1"), Compared::default());
    let older = format!("{SETUP}; PRAGMA foreign_keys = OFF; INSERT INTO c VALUES (9)");
    let compared = judged(&older, "SELECT 1");
    assert!(compared.broken.is_empty(), "{compared:?}");
    assert_eq!(compared.already.len(), 1, "{compared:?}");
}

#[test]
fn a_child_key_that_stops_being_a_key_is_reported() {
    // Enforcement off, so that a key which is already a mismatch can be given
    // rows.
    let setup = |references: &str| {
        format!(
            "PRAGMA foreign_keys = OFF;
             CREATE TABLE p(id integer PRIMARY KEY, code integer NOT NULL);
             CREATE TABLE c(p integer REFERENCES {references});
             INSERT INTO p VALUES (1, 10); INSERT INTO c VALUES (1)"
        )
    };
    let rebuilt = |columns: &str| {
        format!(
            "CREATE TABLE n({columns}); INSERT INTO n SELECT id, code FROM p; DROP TABLE p;
             ALTER TABLE n RENAME TO p"
        )
    };
    const SAME: &str = "id integer PRIMARY KEY, code integer NOT NULL";
    const MOVED: &str = "id integer, code integer PRIMARY KEY";

    // A finding, not an error that ends the check.
    let broken = judged(&setup("p(id)"), &rebuilt(MOVED)).broken;
    assert_eq!(broken.len(), 1, "{broken:?}");
    assert!(broken[0].contains("foreign keys of `c`"), "{broken:?}");
    assert!(broken[0].contains("foreign key mismatch"), "{broken:?}");
    // A key that names no column follows the primary key to its new column, so
    // only the rows speak.
    let broken = judged(&setup("p"), &rebuilt(MOVED)).broken;
    assert_eq!(broken.len(), 1, "{broken:?}");
    assert!(broken[0].starts_with("1 more row(s)"), "{broken:?}");
    // Negative: the key stays, and the untouched child with it.
    assert_eq!(judged(&setup("p(id)"), &rebuilt(SAME)), Compared::default());
    // A key that could not be checked before: what shows once it can is noted
    // and not charged.
    let compared = judged(&setup("p(code)"), &rebuilt(MOVED));
    assert!(compared.broken.is_empty(), "{compared:?}");
    assert_eq!(compared.not_compared.len(), 1, "{compared:?}");

    // Why keys are asked table by table (DEC-2950.23): one such key makes the
    // unqualified pragma raise instead of answering.
    let mut db = file(&setup("p(code)"));
    let error = db
        .connection()
        .query("PRAGMA main.foreign_key_check", &[])
        .expect_err("raises");
    assert!(
        error.to_string().contains("foreign key mismatch"),
        "{error}"
    );
}

#[test]
fn only_what_broke_after_the_snapshot_is_charged() {
    let mut db = file(
        "CREATE TABLE t(a integer, b integer); CREATE TABLE gone(a);
         CREATE VIEW old AS SELECT a FROM gone; DROP TABLE gone;
         CREATE VIEW kept AS SELECT b FROM t",
    );
    let c = db.connection();
    let before = resolution(c).expect("before");
    let nothing = ChangeSet {
        changes: Vec::new(),
    };
    let same = compare(c, &before, &nothing).expect("asked");
    assert!(same.broken.is_empty(), "{same:?}");
    assert!(same.not_compared.is_empty(), "{same:?}");
    assert_eq!(same.already.len(), 1, "{same:?}");
    assert!(same.already[0].contains("`old`"), "{same:?}");

    c.execute_batch("DROP TABLE t; CREATE TABLE t(a integer)")
        .expect("without b");
    let after = compare(c, &before, &nothing).expect("asked");
    assert_eq!(after.already, same.already);
    assert_eq!(after.broken.len(), 1, "{after:?}");
    assert!(after.broken[0].contains("`kept`"), "{after:?}");
}

#[test]
fn what_failed_under_a_name_the_plan_changed_is_not_charged() {
    let from = declared_from("CREATE TABLE t(a integer)");
    let to = declared_from("CREATE TABLE u(b integer)");
    let plan = pbps_diff::diff(
        pbps_diff::Side {
            schema: &from,
            ids: &ids(&from, &[]),
        },
        pbps_diff::Side {
            schema: &to,
            ids: &ids(&to, &[("u", "t"), ("u.b", "t.a")]),
        },
        &Sqlite::default(),
        &pbps_model::Hints::default(),
    )
    .expect("plans");
    let mut db = file(
        "CREATE TABLE p(id integer PRIMARY KEY); CREATE TABLE t(a integer REFERENCES p(id));
         PRAGMA foreign_keys = OFF; INSERT INTO t VALUES (7)",
    );
    let c = db.connection();
    let before = resolution(c).expect("before");
    c.execute_batch("ALTER TABLE t RENAME TO u; ALTER TABLE u RENAME COLUMN a TO b")
        .expect("renamed");
    let compared = compare(c, &before, &plan).expect("asked");
    assert!(compared.broken.is_empty(), "{compared:?}");
    // Negative: a plan that made no rename excuses nothing.
    let nothing = ChangeSet {
        changes: Vec::new(),
    };
    let unexplained = compare(c, &before, &nothing).expect("asked");
    assert_eq!(unexplained.broken.len(), 1, "{unexplained:?}");
}

/// What `change` newly breaks in a database made by `setup`.
fn broke(setup: &str, change: &str) -> Vec<String> {
    let mut db = file(setup);
    let c = db.connection();
    let before = resolution(c).expect("before");
    c.execute_batch(change)
        .unwrap_or_else(|e| panic!("{setup}: {change}: {e}"));
    resolution(c)
        .expect("after")
        .new_since(&before, &Renamed::default())
}

/// `UPDATE OF` a name of the rowid watches the rowid, on a table and on a view,
/// so it is not a missing column. A view's can be written and not read, and the
/// write fires the trigger.
#[test]
fn a_name_of_the_rowid_in_a_list_is_not_a_missing_column() {
    for (owner, timing) in [("t", "AFTER"), ("v", "INSTEAD OF")] {
        for name in ["rowid", "_rowid_", "oid", "\"ROWID\""] {
            let setup = format!(
                "CREATE TABLE t(a); CREATE VIEW v AS SELECT a FROM t; CREATE TABLE fired(n); \
                 INSERT INTO t VALUES (1); CREATE TRIGGER g {timing} UPDATE OF {name} ON {owner} \
                 BEGIN INSERT INTO fired VALUES (1); END"
            );
            let mut db = file(&setup);
            let c = db.connection();
            let found = resolution(c).expect("asked");
            assert!(
                found
                    .found
                    .iter()
                    .all(|u| u.what != "update list of trigger"),
                "{setup}: {found:?}"
            );
            let written = name.trim_matches('"');
            c.execute_batch(&format!("UPDATE {owner} SET {written} = 1"))
                .expect("written");
            assert_eq!(count(c, "SELECT count(*) FROM fired"), 1, "{setup}");
        }
    }
}

/// SQLite keeps a view's trigger `UPDATE OF` a column the view no longer has,
/// creates it so, and says nothing (#3017).
#[test]
fn a_view_trigger_left_watching_a_column_the_view_lost_is_a_finding() {
    const SETUP: &str = "CREATE TABLE t(a, c); CREATE VIEW v AS SELECT a, c AS x FROM t; \
         CREATE TRIGGER g INSTEAD OF UPDATE OF a, x ON v BEGIN SELECT 1; END";
    // The view edited as a plan edits one: dropped and made again, with it.
    const EDIT: &str = "DROP TRIGGER g; DROP VIEW v; CREATE VIEW v AS SELECT a, c AS y FROM t; \
         CREATE TRIGGER g INSTEAD OF UPDATE OF a, x ON v BEGIN SELECT 1; END";
    let lines = broke(SETUP, EDIT);
    assert_eq!(
        lines,
        [
            "the trigger `g` does not fire for all it lists after the plan: it is `UPDATE OF x` \
          and `v` has no such column, so SQLite never fires it for that name"
        ]
    );
    // What the finding stands for: the column the view has now fires nothing.
    let mut db = file(SETUP);
    let c = db.connection();
    c.execute_batch(EDIT).expect("the engine takes it");
    let error = c
        .execute_batch("INSERT INTO t VALUES (1, 2); UPDATE v SET y = 3")
        .expect_err("no trigger takes it")
        .to_string();
    assert!(error.contains("because it is a view"), "{error}");
    // A list with nothing left in it says so too, beside the update the view
    // then takes none of.
    let lines = broke(
        "CREATE TABLE t(a); CREATE VIEW v AS SELECT a FROM t",
        "CREATE TRIGGER g INSTEAD OF UPDATE OF nope ON v BEGIN SELECT 1; END",
    );
    assert!(
        lines.iter().any(|line| line.contains("`UPDATE OF nope`")),
        "{lines:?}"
    );
}

/// A `WITHOUT ROWID` table has no rowid: a list that names one there never
/// fires for it.
#[test]
fn a_rowid_name_watched_on_a_without_rowid_table_is_a_finding() {
    const SETUP: &str = "CREATE TABLE w(k text PRIMARY KEY) WITHOUT ROWID";
    const CREATE: &str = "CREATE TRIGGER g AFTER UPDATE OF rowid ON w BEGIN SELECT 1; END";
    let lines = broke(SETUP, CREATE);
    assert!(
        lines.iter().any(|line| line.contains("`UPDATE OF rowid`")),
        "{lines:?}"
    );
    let mut db = file(&format!("{SETUP}; {CREATE}"));
    let error = db
        .connection()
        .execute_batch("UPDATE w SET rowid = 1")
        .expect_err("no rowid to write")
        .to_string();
    assert!(error.contains("no such column: rowid"), "{error}");
}

/// SQLite keeps a list as it was written and compares its names without case,
/// so one lost column listed in two spellings is one thing lost, not two.
#[test]
fn a_name_listed_in_two_cases_is_one_finding_under_its_first_spelling() {
    const VIEW: &str =
        "CREATE TABLE t(a, c); CREATE VIEW v AS SELECT a, c AS gone, c AS Other FROM t";
    let trigger = |list: &str| {
        format!("CREATE TRIGGER g INSTEAD OF UPDATE OF {list} ON v BEGIN SELECT 1; END")
    };
    // The view edited as a plan edits one: dropped and made again, with its
    // trigger, and without two of its columns.
    let edit = |list: &str| {
        format!(
            "DROP TRIGGER g; DROP VIEW v; CREATE VIEW v AS SELECT a FROM t; {}",
            trigger(list)
        )
    };
    // What the engine stores is the list as written, both spellings.
    let mut db = file(&format!("{VIEW}; {}", trigger("a, gone, GONE")));
    let stored = db
        .connection()
        .query("SELECT sql FROM sqlite_schema WHERE type = 'trigger'", &[])
        .expect("read");
    assert!(
        stored[0].text(0).expect("text").contains("a, gone, GONE"),
        "{stored:?}"
    );
    let lines = broke(
        &format!("{VIEW}; {}", trigger("a, gone, GONE")),
        &edit("a, gone, GONE"),
    );
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].contains("`UPDATE OF gone`"), "{lines:?}");
    // Negative: two names that differ by more than case are two findings, each
    // under the spelling it was first written in.
    let list = "a, gone, Other, OTHER";
    let lines = broke(&format!("{VIEW}; {}", trigger(list)), &edit(list));
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert!(lines.iter().any(|line| line.contains("`UPDATE OF gone`")));
    assert!(lines.iter().any(|line| line.contains("`UPDATE OF Other`")));
}

/// One resolution reads each stored trigger's head once, for every check that
/// needs it: the tokenizer walks the whole statement, body included.
#[test]
fn a_triggers_head_is_read_once_for_all_the_checks_of_a_resolution() {
    let mut db = file(
        "CREATE TABLE t(a); CREATE VIEW v AS SELECT a FROM t; \
         CREATE TRIGGER g INSTEAD OF UPDATE OF a ON v BEGIN SELECT 1; END; \
         CREATE TRIGGER k INSTEAD OF INSERT ON v BEGIN SELECT 1; END; \
         CREATE TRIGGER h AFTER INSERT ON t BEGIN SELECT 1; END",
    );
    let heads = || super::STORED_HEADS.with(std::cell::Cell::get);
    let start = heads();
    resolution(db.connection()).expect("asked");
    assert_eq!(heads() - start, 3);
    // Negative: no trigger, no head to read.
    let mut db = file("CREATE TABLE t(a); CREATE VIEW v AS SELECT a FROM t");
    let start = heads();
    resolution(db.connection()).expect("asked");
    assert_eq!(heads() - start, 0);
}

/// A stored trigger's statement is given to the tokenizer once for all the
/// checks of a resolution, body and all. Measured by the bytes the tokenizer is
/// given, not by how often a function is called: a function that read the
/// statement and then its definition again would call it once too.
#[test]
fn the_tokenizer_is_given_each_stored_trigger_statement_once() {
    let lexed = |body: &str| {
        let mut db = file(&format!(
            "CREATE TABLE t(a); CREATE VIEW v AS SELECT a FROM t; \
             CREATE TRIGGER g INSTEAD OF UPDATE OF a ON v BEGIN {body} END; \
             CREATE TRIGGER h AFTER INSERT ON t BEGIN {body} END"
        ));
        let stored: usize = db
            .connection()
            .query(
                "SELECT length(CAST(sql AS BLOB)) FROM sqlite_schema WHERE type = 'trigger'",
                &[],
            )
            .expect("triggers")
            .iter()
            .map(|row| usize::try_from(row.integer(0).expect("a length")).expect("a size"))
            .sum();
        let start = crate::catalog::text::lexed_bytes();
        resolution(db.connection()).expect("asked");
        (crate::catalog::text::lexed_bytes() - start, stored)
    };
    let (bytes, stored) = lexed(&"SELECT 1; ".repeat(10_000));
    // Two statements of about 100 KB each.
    assert!(stored > 200_000, "{stored}");
    assert_eq!(bytes, stored, "the statements were tokenized {bytes} bytes");
    // Negative: with no body to speak of the count is the length all the same,
    // so it is not a count that is always large.
    let (bytes, stored) = lexed("SELECT 1;");
    assert!(0 < stored && stored < 500, "{stored}");
    assert_eq!(bytes, stored);
}

/// A plan's verdict keys the findings from before it once, whichever of its
/// parts is asked: the work is the production call sequence's and not each
/// method's.
#[test]
fn the_verdict_of_a_plan_keys_the_findings_from_before_it_once() {
    let list: Vec<String> = (0..200).map(|i| format!("x{i}")).collect();
    let mut db = file(&format!(
        "CREATE TABLE t(a); CREATE VIEW v AS SELECT a FROM t; \
         CREATE TRIGGER g INSTEAD OF UPDATE OF a, {} ON v BEGIN SELECT 1; END",
        list.join(", ")
    ));
    let c = db.connection();
    let before = resolution(c).expect("before");
    // Only the findings are named: nothing here is a failed write, so what was
    // asked is not (round 8: a healthy plan renaming many columns paid for it).
    let parts: usize = before.found.iter().map(|item| item.about.len()).sum();
    assert!(
        parts > 0 && before.relations != Default::default(),
        "{before:?}"
    );
    let named = || super::RENAMED_PARTS.with(std::cell::Cell::get);
    let start = named();
    let compared = compare(c, &before, &ChangeSet::default()).expect("compared");
    assert_eq!(named() - start, parts);
    assert_eq!(compared.already.len(), 200, "{compared:?}");
    assert!(compared.broken.is_empty() && compared.not_compared.is_empty());
}

#[test]
fn a_watched_name_that_is_there_and_a_trigger_with_no_list_are_not_findings() {
    for setup in [
        "CREATE TABLE t(a, \"b c\", d integer GENERATED ALWAYS AS (a + 1)); \
         CREATE TRIGGER g AFTER UPDATE OF A, \"B C\", d, rowid, _rowid_, oid ON t BEGIN SELECT 1; END",
        "CREATE TABLE t(a, [b c]); \
         CREATE TRIGGER g BEFORE UPDATE OF 'a', `b c` ON t BEGIN SELECT 1; END",
        "CREATE TABLE T(a); CREATE TRIGGER g AFTER UPDATE ON t BEGIN SELECT 1; END; \
         CREATE TRIGGER h AFTER INSERT ON t BEGIN SELECT 1; END",
        "CREATE TABLE t(a, c); CREATE VIEW v AS SELECT a, c AS x FROM t; \
         CREATE TRIGGER g INSTEAD OF UPDATE OF X ON V BEGIN SELECT 1; END",
        "CREATE TABLE t(a); CREATE VIEW v AS SELECT a FROM t; \
         CREATE TRIGGER g INSTEAD OF UPDATE OF a, rowid, _rowid_, OID ON V BEGIN SELECT 1; END",
    ] {
        let mut db = file(setup);
        let resolved = resolution(db.connection()).expect("asked");
        assert!(resolved.found.is_empty(), "{setup}: {resolved:?}");
    }
}

/// A trigger inert before the plan is a note, under the names the plan gave. It
/// excuses no other trigger of the same table and name.
#[test]
fn a_trigger_inert_before_the_plan_is_not_charged_to_it() {
    const SETUP: &str = "CREATE TABLE t(a, b); \
         CREATE TRIGGER old AFTER UPDATE OF gone ON t BEGIN SELECT 1; END";
    let mut db = file(SETUP);
    let c = db.connection();
    let before = resolution(c).expect("before");
    assert!(
        matches!(before.failing().as_slice(), [line] if line.contains("`old` does not resolve")),
        "{before:?}"
    );
    c.execute_batch("ALTER TABLE t DROP COLUMN b; ALTER TABLE t RENAME TO t2")
        .expect("changed");
    let renamed = Renamed {
        tables: vec![("t".to_owned(), "t2".to_owned())],
        columns: Vec::new(),
    };
    let after = resolution(c).expect("after");
    assert!(after.new_since(&before, &renamed).is_empty(), "{after:?}");
    c.execute_batch("CREATE TRIGGER new AFTER UPDATE OF gone ON t2 BEGIN SELECT 1; END")
        .expect("the engine takes it");
    let lines = resolution(c).expect("after").new_since(&before, &renamed);
    assert!(
        lines.len() == 1 && lines[0].starts_with("the trigger `new` "),
        "{lines:?}"
    );
}

/// A view that does not resolve has no columns to read: its list is unknown,
/// not empty and not missing, so what is found once the view is mended is not
/// the plan's.
#[test]
fn the_list_of_a_trigger_on_a_broken_view_is_not_read_as_clean() {
    let mut db = file(
        "CREATE TABLE gone(x); CREATE VIEW v AS SELECT x FROM gone; \
         CREATE TRIGGER g INSTEAD OF UPDATE OF nope ON v BEGIN SELECT 1; END",
    );
    let c = db.connection();
    c.execute_batch("DROP TABLE gone").expect("broken");
    let before = resolution(c).expect("before");
    c.execute_batch("CREATE TABLE gone(x)").expect("mended");
    let after = resolution(c).expect("after");
    let renamed = Renamed::default();
    assert!(
        !after
            .new_since(&before, &renamed)
            .iter()
            .any(|line| line.contains("`UPDATE OF nope`")),
        "{after:?}"
    );
    assert!(
        after
            .not_compared(&before, &renamed)
            .iter()
            .any(|line| line.contains("`UPDATE OF nope`")),
        "{after:?}"
    );
}

/// SQLite reads U+FEFF as white space where a token starts, so a bare name
/// after one is the column and the trigger fires for it. Quoted with the name,
/// or at the name's end, it is part of another name.
#[test]
fn a_byte_order_mark_before_a_bare_name_is_no_part_of_it() {
    const SETUP: &str = "CREATE TABLE t(a, b); CREATE VIEW v AS SELECT a, b FROM t; \
                         CREATE TABLE log(n); INSERT INTO t VALUES(0, 0)";
    for (owner, timing) in [("t", "AFTER"), ("v", "INSTEAD OF")] {
        for (listed, is_the_column) in [
            ("\u{feff}a", true),
            ("\u{feff}\u{feff}a", true),
            ("\"\u{feff}a\"", false),
            ("[\u{feff}a]", false),
            ("a\u{feff}", false),
        ] {
            // `b` stays listed, so a view is writable whatever `listed` names.
            let trigger = format!(
                "CREATE TRIGGER g {timing} UPDATE OF b, {listed} ON {owner} \
                 BEGIN INSERT INTO log VALUES (1); END"
            );
            let mut db = file(&format!("{SETUP}; {trigger}"));
            let c = db.connection();
            // A view refuses the write that none of its triggers fires for.
            let written = c.execute_batch(&format!("UPDATE {owner} SET a = 1"));
            assert_eq!(
                written.is_ok(),
                is_the_column || owner == "t",
                "{trigger:?}: {written:?}"
            );
            let fired = c.query("SELECT 1 FROM log", &[]).expect("read").len();
            assert_eq!(fired, usize::from(is_the_column), "{trigger:?}");

            let found = broke(SETUP, &trigger);
            if is_the_column {
                assert!(found.is_empty(), "{trigger:?}: {found:?}");
            } else {
                assert_eq!(found.len(), 1, "{trigger:?}: {found:?}");
                assert!(found[0].contains("has no such column"), "{found:?}");
            }
        }
    }
}

/// `table_list` walks the whole schema even for one name, so a resolution asks
/// it once, however many tables and views have a trigger with a list. What it
/// says of a table is found under the trigger's own spelling of the name.
#[test]
fn the_tables_are_listed_once_however_many_have_a_watched_trigger() {
    let mut db = file(
        "CREATE TABLE a(x); CREATE TABLE b(x); \
         CREATE TABLE w(k PRIMARY KEY) WITHOUT ROWID; CREATE VIEW v AS SELECT x FROM a; \
         CREATE TRIGGER on_a AFTER UPDATE OF x ON a BEGIN SELECT 1; END; \
         CREATE TRIGGER on_b AFTER UPDATE OF rowid ON B BEGIN SELECT 1; END; \
         CREATE TRIGGER on_w AFTER UPDATE OF rowid ON W BEGIN SELECT 1; END; \
         CREATE TRIGGER on_v INSTEAD OF UPDATE OF x ON v BEGIN SELECT 1; END",
    );
    let asked = || TABLE_LISTS.with(std::cell::Cell::get);
    let before = asked();
    let found = resolution(db.connection()).expect("asked");
    assert_eq!(asked() - before, 1);
    let failing = found.failing();
    assert_eq!(failing.len(), 1, "{failing:?}");
    assert!(failing[0].contains("`on_w`"), "{failing:?}");
}

/// A view that does not resolve makes unknown the names its triggers listed
/// then, and no other: a name the plan adds while it mends the view is the
/// plan's.
#[test]
fn only_the_names_listed_while_the_view_was_broken_are_unknown() {
    const BROKEN: &str = "CREATE TABLE gone(a); CREATE VIEW v AS SELECT * FROM gone; \
         CREATE TRIGGER g INSTEAD OF UPDATE OF a ON v BEGIN SELECT 1; END; DROP TABLE gone";
    let trigger = |name: &str, list: &str| {
        format!("CREATE TRIGGER {name} INSTEAD OF UPDATE OF {list} ON v BEGIN SELECT 1; END")
    };
    // (the plan, the names it is refused for, the names it could not compare),
    // each as `trigger: name`.
    for (change, new, unknown) in [
        (
            format!(
                "CREATE TABLE gone(a); DROP TRIGGER g; {}",
                trigger("g", "a, typo")
            ),
            &["g: typo"][..],
            &[][..],
        ),
        // Negative: the list unchanged, and all of it there.
        ("CREATE TABLE gone(a)".to_owned(), &[], &[]),
        // A name listed then and missing now was not seen to be there: it is
        // not the plan's, and is said apart (DEC-3093.10).
        ("CREATE TABLE gone(b)".to_owned(), &[], &["g: a"]),
        // That name alone, however it is spelled now.
        (
            format!(
                "CREATE TABLE gone(b); DROP TRIGGER g; {}",
                trigger("g", "A, typo")
            ),
            &["g: typo"],
            &["g: A"],
        ),
        // And for that trigger alone.
        (
            format!("CREATE TABLE gone(b); {}", trigger("h", "a")),
            &["h: a"],
            &["g: a"],
        ),
    ] {
        let mut db = file(BROKEN);
        let c = db.connection();
        let before = resolution(c).expect("before");
        c.execute_batch(&change).expect("changed");
        let after = resolution(c).expect("after");
        let renamed = Renamed::default();
        let lists = |lines: Vec<String>| -> Vec<String> {
            let mut found: Vec<String> = lines
                .iter()
                .filter(|line| line.contains("`UPDATE OF "))
                .map(|line| {
                    let name = line.split('`').nth(1).expect("the trigger");
                    let column = line.split("`UPDATE OF ").nth(1).expect("the list");
                    format!("{name}: {}", column.split('`').next().expect("the name"))
                })
                .collect();
            found.sort();
            found
        };
        assert_eq!(
            lists(after.new_since(&before, &renamed)),
            new,
            "{change}: {after:?}"
        );
        assert_eq!(
            lists(after.not_compared(&before, &renamed)),
            unknown,
            "{change}: {after:?}"
        );
    }
}

/// An unknown from before a plan excuses what it is about and what lies under
/// it, a trigger's whole list or one name of it, and an earlier failure is the
/// same finding only about exactly the same things. Both under the names the
/// plan gave, without ASCII case.
#[test]
fn an_earlier_finding_is_found_by_everything_it_is_about() {
    let said = |about: &[About], detail: Detail| Unresolved {
        what: "update list of trigger",
        name: "g".to_owned(),
        about: about.to_vec(),
        detail,
    };
    let table = |name: &str| About::Table(name.to_owned());
    let trigger = |name: &str| About::Trigger(name.to_owned());
    let column = |name: &str| About::Column("P2".to_owned(), name.to_owned());
    let failed = || Detail::Failed("no".to_owned());
    let renamed = Renamed {
        tables: vec![("p".to_owned(), "p2".to_owned())],
        columns: Vec::new(),
    };
    let whole = [table("p"), trigger("g")];
    let one = [
        table("p"),
        trigger("g"),
        About::Column("p".to_owned(), "X".to_owned()),
    ];
    // (before, what it answered, after, new lines, lines not compared)
    for (was, answer, now, new, apart) in [
        // An unread list excuses every name of that trigger, and no other's.
        (
            &whole[..],
            Detail::Unknown,
            [table("P2"), trigger("G"), column("y")],
            0,
            1,
        ),
        (
            &whole[..],
            Detail::Unknown,
            [table("p2"), trigger("h"), column("y")],
            1,
            0,
        ),
        // One name's unknown excuses that name, and no other.
        (
            &one[..],
            Detail::Unknown,
            [table("p2"), trigger("g"), column("x")],
            0,
            1,
        ),
        (
            &one[..],
            Detail::Unknown,
            [table("p2"), trigger("g"), column("y")],
            1,
            0,
        ),
        // A failure is not found by the first parts of another.
        (
            &whole[..],
            failed(),
            [table("p2"), trigger("g"), column("x")],
            1,
            0,
        ),
        (
            &one[..],
            failed(),
            [table("p2"), trigger("g"), column("x")],
            0,
            0,
        ),
    ] {
        let before = resolved(vec![said(was, answer)]);
        let after = resolved(vec![said(&now, failed())]);
        let found = (
            after.new_since(&before, &renamed).len(),
            after.not_compared(&before, &renamed).len(),
        );
        assert_eq!(found, (new, apart), "{before:?} {after:?}");
    }
    // An unknown about a thing stands whatever else was said of it.
    for answers in [[failed(), Detail::Unknown], [Detail::Unknown, failed()]] {
        let before = resolved(answers.map(|detail| said(&whole, detail)).to_vec());
        let after = resolved(vec![said(&[table("p2"), trigger("g")], failed())]);
        assert_eq!(after.not_compared(&before, &renamed).len(), 1, "{before:?}");
        assert!(after.new_since(&before, &renamed).is_empty(), "{before:?}");
    }
    // Nothing shorter than an unknown lies under it.
    let before = resolved(vec![said(&one, Detail::Unknown)]);
    let after = resolved(vec![said(&[table("p2"), trigger("g")], failed())]);
    assert_eq!(after.new_since(&before, &renamed).len(), 1);
    // Of two answers about the same things the first is the earlier one.
    let before = resolved(vec![
        said(&whole, Detail::Rows(1)),
        said(&whole, Detail::Rows(5)),
    ]);
    let after = resolved(vec![said(&[table("p2"), trigger("g")], Detail::Rows(3))]);
    let new = after.new_since(&before, &renamed);
    assert!(new[0].starts_with("2 more row(s)"), "{new:?}");
}

/// The findings from before a plan are keyed once and looked up: each of their
/// parts is named after the plan one time, however many findings are compared.
#[test]
fn the_findings_before_a_plan_are_keyed_once_however_many_are_compared() {
    let list: Vec<String> = (0..200).map(|i| format!("x{i}")).collect();
    let list = list.join(", ");
    // A list that stays as it was, and one that could not be read then.
    for (setup, change, apart) in [
        (
            format!(
                "CREATE TABLE t(a); CREATE VIEW v AS SELECT a FROM t; \
                 CREATE TRIGGER g INSTEAD OF UPDATE OF a, {list} ON v BEGIN SELECT 1; END"
            ),
            "CREATE TABLE other(a)",
            0,
        ),
        (
            format!(
                "CREATE TABLE gone(a); CREATE VIEW v AS SELECT * FROM gone; \
                 CREATE TRIGGER g INSTEAD OF UPDATE OF a, {list} ON v BEGIN SELECT 1; END; \
                 DROP TABLE gone"
            ),
            "CREATE TABLE gone(a)",
            200,
        ),
    ] {
        let mut db = file(&setup);
        let c = db.connection();
        let before = resolution(c).expect("before");
        c.execute_batch(change).expect("changed");
        let after = resolution(c).expect("after");
        let parts: usize = before.found.iter().map(|item| item.about.len()).sum();
        let named = || super::RENAMED_PARTS.with(std::cell::Cell::get);
        let renamed = Renamed::default();

        let start = named();
        assert!(after.new_since(&before, &renamed).is_empty());
        assert_eq!(named() - start, parts, "{change}");
        let start = named();
        assert_eq!(after.not_compared(&before, &renamed).len(), apart);
        assert_eq!(named() - start, parts, "{change}");
    }

    // A foreign key's finding is about every column on both sides. Only fronts
    // as long as an unknown of its kind are looked up: none where there is no
    // unknown, and one part where another table's keys went unchecked.
    let columns: Vec<String> = (0..32).map(|i| format!("c{i}")).collect();
    let (list, ones) = (columns.join(", "), vec!["1"; 32].join(", "));
    let looked = || super::FRONT_PARTS.with(std::cell::Cell::get);
    for (unchecked, new_since, not_compared) in [
        ("", 0, 0),
        // An answer that could not be asked is not looked up in either: it
        // says nothing as a line.
        (
            "CREATE TABLE e(x); CREATE TABLE d(y REFERENCES e(x));",
            1,
            1,
        ),
    ] {
        let mut db = file(&format!(
            "{unchecked} CREATE TABLE p({list}, PRIMARY KEY ({list})); \
             CREATE TABLE c({list}, FOREIGN KEY ({list}) REFERENCES p({list})); \
             PRAGMA foreign_keys = OFF; INSERT INTO c VALUES ({ones}); PRAGMA foreign_keys = ON"
        ));
        let before = resolution(db.connection()).expect("before");
        assert!(
            before.found.iter().any(|item| item.about.len() == 66),
            "{before:?}"
        );
        let renamed = Renamed::default();
        let start = looked();
        assert!(before.new_since(&before, &renamed).is_empty());
        assert_eq!(looked() - start, new_since, "{unchecked}");
        let start = looked();
        assert!(before.not_compared(&before, &renamed).is_empty());
        assert_eq!(looked() - start, not_compared, "{unchecked}");
    }
}

/// One kind can hold unknowns of two lengths, a trigger whose list was not read
/// and one name of another's: both are looked up.
#[test]
fn unknowns_of_two_lengths_of_one_kind_both_excuse() {
    let said = |trigger: &str, column: Option<&str>, detail: Detail| {
        let mut about = vec![
            About::Table("v".to_owned()),
            About::Trigger(trigger.to_owned()),
        ];
        about.extend(column.map(|c| About::Column("v".to_owned(), c.to_owned())));
        Unresolved {
            what: "update list of trigger",
            name: trigger.to_owned(),
            about,
            detail,
        }
    };
    let failed = || Detail::Failed("no".to_owned());
    let before = resolved(vec![
        said("g", None, Detail::Unknown),
        said("h", Some("x"), Detail::Unknown),
    ]);
    let after = resolved(vec![
        said("g", Some("y"), failed()),
        said("h", Some("x"), failed()),
        said("h", Some("y"), failed()),
    ]);
    let renamed = Renamed::default();
    assert_eq!(after.new_since(&before, &renamed).len(), 1);
    assert_eq!(after.not_compared(&before, &renamed).len(), 2);
}

// ---- #3347: a finding about a trigger is that trigger's ----

const TWO: &str = "CREATE TABLE t(a, b); CREATE TABLE h(n); ";
const OLD_UPDATE: &str =
    "CREATE TRIGGER old AFTER UPDATE OF a ON t BEGIN INSERT INTO gone VALUES (1); END; ";
const OTHER_UPDATE: &str =
    "CREATE TRIGGER other AFTER UPDATE OF b ON t BEGIN INSERT INTO h VALUES (1); END; ";

/// What `change` newly breaks, and what it leaves that could not be asked before.
fn asked(setup: &str, change: &str) -> (Vec<String>, Vec<String>) {
    let mut db = file(setup);
    let c = db.connection();
    let before = resolution(c).expect("before");
    c.execute_batch(change)
        .unwrap_or_else(|e| panic!("{setup}: {change}: {e}"));
    let after = resolution(c).expect("after");
    let renamed = Renamed::default();
    (
        after.new_since(&before, &renamed),
        after.not_compared(&before, &renamed),
    )
}

/// The one line `found` has, naming `trigger` on `owner`.
#[track_caller]
fn names_one(found: &[String], trigger: &str, owner: &str, words: &str) {
    assert_eq!(found.len(), 1, "{found:?}");
    let line = &found[0];
    assert!(
        line.contains(&format!("the trigger `{trigger}` on `{owner}`")) && line.contains(words),
        "{found:?}"
    );
}

/// The rows of #3347: one trigger broken before the plan, and the plan breaks
/// another of the same table and the same kind of write. The key of a finding is
/// the trigger, not the write, so the old one hides nothing.
#[test]
fn a_trigger_already_broken_hides_no_other_trigger_the_plan_breaks() {
    let insert = |name: &str, table: &str| {
        format!(
            "CREATE TRIGGER {name} AFTER INSERT ON t BEGIN INSERT INTO {table} VALUES (1); END; "
        )
    };
    // (the database, the plan, the trigger reported, the words)
    let rows = [
        (
            format!("{TWO}{OLD_UPDATE}{OTHER_UPDATE}"),
            "DROP TABLE h".to_owned(),
            "other",
            "main.h",
        ),
        (
            format!("{TWO}{OTHER_UPDATE}{OLD_UPDATE}"),
            "DROP TABLE h".to_owned(),
            "other",
            "main.h",
        ),
        (
            format!("{TWO}{OLD_UPDATE}"),
            "CREATE TRIGGER added AFTER UPDATE OF b ON t BEGIN INSERT INTO missing VALUES (1); END"
                .to_owned(),
            "added",
            "main.missing",
        ),
        (
            format!("{TWO}{}{}", insert("i_old", "gone"), insert("i_other", "h")),
            "DROP TABLE h".to_owned(),
            "i_other",
            "main.h",
        ),
        // The control: nothing was broken before.
        (
            format!("{TWO}{OTHER_UPDATE}"),
            "DROP TABLE h".to_owned(),
            "other",
            "main.h",
        ),
    ];
    for (setup, change, trigger, words) in rows {
        let (new, not_compared) = asked(&setup, &change);
        names_one(&new, trigger, "t", words);
        assert!(not_compared.is_empty(), "{not_compared:?}");
    }
}

#[test]
fn a_trigger_broken_before_and_after_is_not_reported() {
    // Only the old one is broken, before and after, and a plan touches something
    // else.
    let setup = format!("{TWO}{OLD_UPDATE}{OTHER_UPDATE}CREATE TABLE z(q)");
    assert!(asked(&setup, "DROP TABLE z").0.is_empty());
    // The same where the engine's words changed: the key is the trigger, and the
    // words are the engine's to reword (#3016).
    let reworded = "DROP TRIGGER old; CREATE TRIGGER old AFTER UPDATE OF a ON t BEGIN \
                    INSERT INTO gone_too VALUES (1); END";
    assert!(asked(&setup, reworded).0.is_empty());
    // Negative: the second one broken by the same plan is the plan's.
    let both = format!("{reworded}; DROP TABLE h");
    names_one(&asked(&setup, &both).0, "other", "t", "main.h");
}

#[test]
fn a_trigger_the_plan_mends_is_not_reported() {
    let setup = format!("{TWO}{OLD_UPDATE}{OTHER_UPDATE}");
    let mend = "DROP TRIGGER old; \
                CREATE TRIGGER old AFTER UPDATE OF a ON t BEGIN INSERT INTO h VALUES (1); END";
    assert!(asked(&setup, mend).0.is_empty());
    // Negative: and the one the plan breaks beside it is reported.
    names_one(
        &asked(&setup, &format!("{mend}; DROP TABLE h")).0,
        "other",
        "t",
        "main.h",
    );
    // Negative: the old one, left as it was while `h` goes, is reported once it
    // reads it (it did not before, so it is the plan's).
    let setup = format!(
        "{TWO}CREATE TRIGGER old AFTER UPDATE OF a ON t BEGIN INSERT INTO h VALUES (1); END; {OTHER_UPDATE}"
    );
    assert_eq!(asked(&setup, "DROP TABLE h").0.len(), 2);
}

#[test]
fn the_same_holds_for_instead_of_triggers_of_a_view() {
    for event in ["INSERT", "DELETE", "UPDATE", "UPDATE OF b"] {
        let make = |name: &str, table: &str| {
            format!(
                "CREATE TRIGGER {name} INSTEAD OF {event} ON v BEGIN \
                 INSERT INTO {table} VALUES (1); END; "
            )
        };
        let setup = format!(
            "{TWO}CREATE VIEW v AS SELECT a, b FROM t; {}{}",
            make("v_old", "gone"),
            make("v_other", "h")
        );
        let (new, _) = asked(&setup, "DROP TABLE h");
        names_one(&new, "v_other", "v", "main.h");
        // Negative: only the old one, before and after.
        let (new, _) = asked(&setup, "CREATE TABLE z(q)");
        assert!(new.is_empty(), "{event}: {new:?}");
    }
}

/// The second comment of #3347: a view that does not resolve before the plan
/// leaves each of its triggers unknown, one by one, so that what the plan adds
/// while it mends the view is the plan's, for any of the three writes.
#[test]
fn a_view_the_plan_mends_excuses_only_the_triggers_it_had() {
    let broken = |event: &str| {
        format!(
            "CREATE TABLE src(x, y); CREATE VIEW bv AS SELECT x, y FROM src; \
             CREATE TRIGGER bv_old INSTEAD OF {event} ON bv BEGIN INSERT INTO h VALUES (1); END; \
             DROP TABLE src; CREATE TABLE h(n)"
        )
    };
    for event in ["INSERT", "DELETE", "UPDATE"] {
        let setup = broken(event);
        // Mending it and breaking what it had: neither new nor clean, and said.
        let (new, not_compared) = asked(&setup, "CREATE TABLE src(x, y); DROP TABLE h");
        assert!(new.is_empty(), "{event}: {new:?}");
        assert!(
            not_compared
                .iter()
                .any(|line| line.contains("`bv_old` on `bv`")),
            "{event}: {not_compared:?}"
        );
        // Mending it and adding a broken trigger of the same write: the plan's.
        let add = format!(
            "CREATE TABLE src(x, y); CREATE TRIGGER bv_new INSTEAD OF {event} ON bv BEGIN \
             INSERT INTO missing VALUES (1); END"
        );
        names_one(&asked(&setup, &add).0, "bv_new", "bv", "main.missing");
        // Negative: mending it and changing nothing else reports nothing.
        let (new, not_compared) = asked(&setup, "CREATE TABLE src(x, y)");
        assert!(
            new.is_empty() && not_compared.is_empty(),
            "{event}: {new:?} {not_compared:?}"
        );
    }
    // What is unknown is known by trigger, for each of the three writes.
    let mut db = file(&broken("INSERT"));
    let found = resolution(db.connection()).expect("asked");
    assert_eq!(
        trigger_of(&found, "bv", "bv_old"),
        BeforeTrigger::Was(Triggered::Unknown)
    );
    // Negative: and no finding is made of a write to a view that does not resolve.
    assert!(
        found.failing().iter().all(|line| !line.contains("bv_old")),
        "{:?}",
        found.failing()
    );
}

/// What a trigger `UPDATE OF` the rowid's names asks: the three are three names,
/// and each is asked with its own.
#[test]
fn an_old_break_under_one_name_excuses_no_new_break_of_another_trigger() {
    for name in ["rowid", "_rowid_", "oid"] {
        for table in [("t", "AFTER"), ("v", "INSTEAD OF")] {
            let setup = format!(
                "{TWO}CREATE VIEW v AS SELECT a, b FROM t; \
                 CREATE TRIGGER old {} UPDATE OF a ON {} BEGIN INSERT INTO gone VALUES (1); END",
                table.1, table.0
            );
            let make = |body: &str| {
                format!(
                    "CREATE TRIGGER fresh {} UPDATE OF {name} ON {} BEGIN INSERT INTO {body} VALUES (1); END",
                    table.1, table.0
                )
            };
            let (new, _) = asked(&setup, &make("missing"));
            names_one(&new, "fresh", table.0, "main.missing");
            // Negative: the same trigger, whole, is nothing.
            assert!(asked(&setup, &make("h")).0.is_empty(), "{name} {table:?}");
        }
    }
}

/// A table with as many columns as the engine takes cannot have the rowid's names
/// added to the one statement that sets every column (`too many columns in set
/// list`, measured); a trigger is asked by one name it lists, so a new trigger
/// `UPDATE OF` a column or a rowid name is asked all the same.
#[test]
fn a_table_at_the_column_limit_takes_a_new_trigger_on_any_list() {
    let columns: Vec<String> = (0..2000).map(|i| format!("c{i}")).collect();
    let setup = format!(
        "CREATE TABLE big({}); CREATE TABLE h(n); \
         CREATE TRIGGER old AFTER UPDATE OF c0 ON big BEGIN INSERT INTO gone VALUES (1); END",
        columns.join(", ")
    );
    let add = |list: &str, table: &str| {
        format!(
            "CREATE TRIGGER fresh AFTER UPDATE OF {list} ON big BEGIN INSERT INTO {table} VALUES (1); END"
        )
    };
    for list in ["c1999", "rowid", "c7, rowid"] {
        names_one(
            &asked(&setup, &add(list, "missing")).0,
            "fresh",
            "big",
            "main.missing",
        );
        // Negative: the same, whole, is nothing, and no refusal is made of the size.
        assert!(asked(&setup, &add(list, "h")).0.is_empty(), "{list}");
    }
    // A trigger with no list takes the one statement that sets every column, which
    // the engine takes at the limit.
    let none = "CREATE TRIGGER fresh AFTER UPDATE ON big BEGIN INSERT INTO missing VALUES (1); END";
    names_one(&asked(&setup, none).0, "fresh", "big", "main.missing");
}

/// The old way, a key by the statement: a view edit that took away a column named
/// `rowid` moved a trigger `UPDATE OF rowid` from the columns' statement to the
/// rowid's, and a break older than the plan read as new. The key is the trigger.
#[test]
fn a_view_edit_that_removes_a_column_named_rowid_leaves_an_old_break_old() {
    let setup = format!(
        "{TWO}CREATE VIEW v AS SELECT a, b AS rowid FROM t; \
         CREATE TRIGGER vt INSTEAD OF UPDATE OF rowid ON v BEGIN INSERT INTO gone VALUES (1); END"
    );
    let edit = "DROP VIEW v; CREATE VIEW v AS SELECT a, b FROM t; \
                CREATE TRIGGER vt INSTEAD OF UPDATE OF rowid ON v BEGIN INSERT INTO gone VALUES (1); END";
    let (new, not_compared) = asked(&setup, edit);
    assert!(
        new.is_empty() && not_compared.is_empty(),
        "{new:?} {not_compared:?}"
    );
    // Negative: the other way round, and a trigger that was whole and is now
    // broken by the edit, are the plan's.
    let whole = format!(
        "{TWO}CREATE VIEW v AS SELECT a, b AS rowid FROM t; \
         CREATE TRIGGER vt INSTEAD OF UPDATE OF rowid ON v BEGIN INSERT INTO h VALUES (1); END"
    );
    let edit_and_drop = "DROP VIEW v; CREATE VIEW v AS SELECT a, b FROM t; \
                         CREATE TRIGGER vt INSTEAD OF UPDATE OF rowid ON v BEGIN \
                         INSERT INTO h VALUES (1); END; DROP TABLE h";
    names_one(&asked(&whole, edit_and_drop).0, "vt", "v", "main.h");
}

/// A view that has a trigger whose only list is a rowid name was refused with
/// `cannot modify`, since the update of its columns fires none: the statements
/// are made from the triggers there are.
#[test]
fn a_view_trigger_whose_only_list_is_a_rowid_name_is_not_refused_as_a_view() {
    for name in ["rowid", "_rowid_", "oid"] {
        let setup = format!("{TWO}CREATE VIEW v AS SELECT a, b FROM t");
        let add = |table: &str| {
            format!(
                "CREATE TRIGGER g INSTEAD OF UPDATE OF {name} ON v BEGIN INSERT INTO {table} VALUES (1); END"
            )
        };
        let (new, not_compared) = asked(&setup, &add("h"));
        assert!(new.is_empty() && not_compared.is_empty(), "{name}: {new:?}");
        // Negative: a body that does not compile is the plan's.
        names_one(&asked(&setup, &add("missing")).0, "g", "v", "main.missing");
    }
    // Negative: a view with no trigger an update fires still answers no write
    // and no finding is made of it.
    let (new, _) = asked(
        &format!("{TWO}CREATE VIEW v AS SELECT a, b FROM t"),
        "CREATE TABLE z(q)",
    );
    assert!(new.is_empty());
}

#[test]
fn a_new_trigger_of_a_rowid_name_with_a_broken_body_is_reported() {
    for name in ["rowid", "_rowid_", "oid", "ROWID"] {
        let add = format!(
            "CREATE TRIGGER g AFTER UPDATE OF {name} ON t BEGIN INSERT INTO missing VALUES (1); END"
        );
        names_one(&asked(TWO, &add).0, "g", "t", "main.missing");
    }
    // Negatives: where the name is no way in, the trigger never fires and the
    // compile says nothing; `watched` has its own line for it.
    let compile_lines = |setup: &str, add: &str| {
        let (new, _) = asked(setup, add);
        new.into_iter()
            .filter(|line| line.contains("does not compile"))
            .collect::<Vec<_>>()
    };
    let without = "CREATE TABLE w(a PRIMARY KEY, b) WITHOUT ROWID";
    let on_w =
        "CREATE TRIGGER g AFTER UPDATE OF rowid ON w BEGIN INSERT INTO missing VALUES (1); END";
    assert!(compile_lines(without, on_w).is_empty());
    let generated = "CREATE TABLE g1(a, b AS (a + 1))";
    let on_generated =
        "CREATE TRIGGER g AFTER UPDATE OF b ON g1 BEGIN INSERT INTO missing VALUES (1); END";
    assert!(compile_lines(generated, on_generated).is_empty());
    // A column that takes the name is a column.
    let named = "CREATE TABLE r(rowid, b)";
    let on_r =
        "CREATE TRIGGER g AFTER UPDATE OF rowid ON r BEGIN INSERT INTO missing VALUES (1); END";
    names_one(&asked(named, on_r).0, "g", "r", "main.missing");
}

/// A trigger whose body writes a table that has a broken trigger is blamed with
/// it: its write does not compile (measured). Pinned, as the limit of asking
/// each trigger alone on its own table.
#[test]
fn a_trigger_whose_body_writes_a_table_with_a_broken_trigger_is_blamed_with_it() {
    let (new, _) = asked(
        "CREATE TABLE t(a); CREATE TABLE u(x); \
         CREATE TRIGGER a_on_t AFTER INSERT ON t BEGIN INSERT INTO u VALUES (1); END",
        "CREATE TRIGGER b_on_u AFTER INSERT ON u BEGIN INSERT INTO gone VALUES (1); END",
    );
    assert_eq!(new.len(), 2, "{new:?}");
    assert!(
        new.iter().any(|line| line.contains("`a_on_t` on `t`")),
        "{new:?}"
    );
    assert!(
        new.iter().any(|line| line.contains("`b_on_u` on `u`")),
        "{new:?}"
    );
}

// ---- #3347: what a write does is two kinds of fact, and nothing else is inferred ----
//
// The tests above are the rows of the issue and of its comments. What follows is
// the rest of the design: the statements asked, what they cost, the two states a
// fact can lack, the connection that may not write, and the reproductions of
// the reviews of PR #3369 (rounds 1 and 2), each a row of the table in DEC-3347.1.

/// What the engine says of one statement, run on the database as it is.
fn engine_says(db: &mut Fresh, sql: &str) -> Option<String> {
    db.connection().query(sql, &[]).err().map(|e| e.to_string())
}

/// The writes this thread has compiled so far.
fn compiled() -> Vec<String> {
    super::COMPILED.with(|asked| asked.borrow().clone())
}

/// The statements that changed a schema on this thread so far.
fn issued() -> usize {
    super::ISSUED.with(std::cell::Cell::get)
}

/// Resolves `db` and returns the writes compiled and the schema statements issued
/// by it.
fn costs(db: &mut Fresh) -> (Vec<String>, usize) {
    let (before, issued_before) = (compiled().len(), issued());
    resolution(db.connection()).expect("asked");
    (compiled().split_off(before), issued() - issued_before)
}

/// The set of writes is made of the columns alone: for every table and view an
/// insert, a delete, an update of each column and an update of each name of the
/// rowid it has, and no trigger is asked alone on a database where nothing fails.
/// Whatever triggers exist changes nothing about it.
#[test]
fn a_database_with_no_broken_trigger_asks_each_write_once_and_no_trigger_alone() {
    // t(a, b): 2 + 2 + 3; h(n): 2 + 1 + 3.
    let tables = TWO;
    let mut bare = file(tables);
    let (asked, changed) = costs(&mut bare);
    assert_eq!((asked.len(), changed), (13, 0), "{asked:?}");
    // The same with a trigger of every event: not one statement more.
    let mut triggered = file(&format!(
        "{tables}CREATE TRIGGER i AFTER INSERT ON t BEGIN INSERT INTO h VALUES (1); END; \
         CREATE TRIGGER d AFTER DELETE ON t BEGIN INSERT INTO h VALUES (1); END; \
         CREATE TRIGGER u AFTER UPDATE OF a ON t BEGIN INSERT INTO h VALUES (1); END; \
         CREATE TRIGGER r AFTER UPDATE OF rowid ON t BEGIN INSERT INTO h VALUES (1); END"
    ));
    let (asked, changed) = costs(&mut triggered);
    assert_eq!((asked.len(), changed), (13, 0), "{asked:?}");
    // A table with no rowid has no name of it, and a column that takes the name
    // keeps it: `WITHOUT ROWID` 2 + 2; a generated `rowid` shadows the alias (and
    // is not set) so 2 + 1 + 2.
    let mut shapes = file(
        "CREATE TABLE w(a PRIMARY KEY, b) WITHOUT ROWID; \
         CREATE TABLE s(a, rowid AS (a + 1))",
    );
    let (asked, _) = costs(&mut shapes);
    assert_eq!(asked.len(), 4 + 5, "{asked:?}");
    // A view is asked all of them as well, so that the first trigger a plan gives
    // it has a baseline: refused as a view is not a failure.
    let mut view = file(&format!("{tables}CREATE VIEW v AS SELECT a, b FROM t"));
    let (asked, changed) = costs(&mut view);
    assert_eq!((asked.len(), changed), (13 + 7, 0), "{asked:?}");
    assert!(resolution(view.connection()).expect("asked").is_empty());
    // Negatives: the engine's own tables are not asked (`sqlite_sequence` takes no
    // write of a user's), and nothing is asked by `EXPLAIN`.
    let mut sequence = file("CREATE TABLE q(id INTEGER PRIMARY KEY AUTOINCREMENT, a)");
    let (asked, _) = costs(&mut sequence);
    assert_eq!(asked.len(), 2 + 2 + 3, "{asked:?}");
    assert!(asked.iter().all(|sql| !sql.contains("sqlite_sequence")));
    assert!(
        asked
            .iter()
            .all(|sql| !sql.to_uppercase().contains("EXPLAIN"))
    );
    assert!(resolution(sequence.connection()).expect("asked").is_empty());
}

/// A wide table is asked an update of each column, which is the one cost that
/// grows with the square of its width. It does not read the engine's `EXPLAIN`
/// rows, which are one for each column of every statement: the writes are
/// compiled and not run, and no statement is a `EXPLAIN`.
#[test]
fn a_wide_table_asks_each_column_and_reads_no_explain_output() {
    let columns: Vec<String> = (0..2000).map(|i| format!("c{i}")).collect();
    let mut db = file(&format!("CREATE TABLE big({})", columns.join(", ")));
    let (asked, changed) = costs(&mut db);
    assert_eq!((asked.len(), changed), (2 + 2000 + 3, 0));
    assert!(
        asked
            .iter()
            .all(|sql| !sql.to_uppercase().contains("EXPLAIN"))
    );
    // Negative: and a statement compiled is not run: no row was made.
    assert_eq!(count(db.connection(), "SELECT count(*) FROM big"), 0);
}

/// A failing owner asks each of its unproven triggers alone: the savepoint, each
/// made to do nothing, the writes the triggers choose asked with all of them so,
/// then each made again as it was, asked, and made to do nothing again, and the
/// rollback. No trigger is asked where the writes compile.
#[test]
fn a_failing_owner_asks_each_trigger_once_with_every_asked_trigger_silent() {
    for n in [1usize, 3, 6] {
        let mut setup = String::from("CREATE TABLE t(a); CREATE TABLE h(n); ");
        for i in 0..n {
            let table = if i == 0 { "gone" } else { "h" };
            setup.push_str(&format!(
                "CREATE TRIGGER g{i} AFTER INSERT ON t BEGIN INSERT INTO {table} VALUES ({i}); END; "
            ));
        }
        let mut db = file(&setup);
        let (asked, changed) = costs(&mut db);
        // The writes of both tables (t: 2 + 1 + 3, h: 2 + 1 + 3), then the one insert
        // statement, once with all silent, and once for each trigger.
        assert_eq!(asked.len(), 12 + 1 + n, "{n} triggers: {asked:?}");
        // The savepoint, a drop and a twin for each, then for each a drop of the
        // twin, the make, the drop and the twin again, the rollback: 2 + 6n.
        assert_eq!(changed, 1 + 2 * n + 4 * n + 1, "{n} triggers");
        let found = resolution(db.connection()).expect("asked");
        assert_eq!(found.failing().len(), 1, "{:?}", found.failing());
    }
}

/// The words the engine gives a write to a view that has no trigger for it. A
/// refusal of this kind is no failure of ours, so a library that changed them
/// would make a note of every view: the test is the alarm.
#[test]
fn a_write_to_a_view_with_no_trigger_is_refused_in_the_words_the_probe_reads() {
    let mut db = file(&format!("{TWO}CREATE VIEW v AS SELECT a, b FROM t"));
    for sql in [
        "INSERT INTO main.v DEFAULT VALUES",
        "DELETE FROM main.v",
        "UPDATE main.v SET a = a",
    ] {
        let error = db.connection().prepares(sql).expect_err("refused");
        assert!(super::refused_as_view(&error, "v"), "{sql}: {error}");
        // Negative: the words name the view they refuse, so they are not the
        // refusal of another relation.
        assert!(!super::refused_as_view(&error, "t"), "{sql}: {error}");
    }
    // Negative: a write that fails for another reason is not that.
    let error = db
        .connection()
        .prepares("DELETE FROM main.nowhere")
        .expect_err("no table");
    assert!(!super::refused_as_view(&error, "v"), "{error}");
    assert!(resolution(db.connection()).expect("asked").is_empty());
}

/// Round 1 F1, and the shape that has no trigger to name: a new `OF a` trigger
/// whose body updates `b` fires the old broken `OF b` trigger, so `UPDATE … SET a`
/// compiled before and does not now. Told as the write, with the engine's words,
/// and naming no trigger.
#[test]
fn a_new_trigger_whose_body_fires_an_old_broken_sibling_is_told_as_the_write() {
    let setup = "CREATE TABLE t(a, b); \
                 CREATE TRIGGER old AFTER UPDATE OF b ON t BEGIN INSERT INTO gone VALUES (1); END";
    let change = "CREATE TRIGGER fresh AFTER UPDATE OF a ON t BEGIN UPDATE t SET b = 1; END";
    let write = "UPDATE main.t SET a = a";
    let mut db = file(setup);
    assert_eq!(engine_says(&mut db, write), None, "worked before the plan");
    let (new, _) = asked(setup, change);
    assert_eq!(new.len(), 1, "{new:?}");
    assert!(
        new[0].contains("an update of `t` (setting `a`)")
            && new[0].contains("did not fail before it")
            && new[0].contains("main.gone")
            && !new[0].contains("fresh")
            && !new[0].contains("old"),
        "{new:?}"
    );
}

/// A new trigger's line stands for its write's, and that is all it does: it is
/// never the only line that keeps a plan from passing. The same table and kind
/// only: a write of another kind that fails in the same plan is still told.
#[test]
fn a_new_trigger_stands_for_its_write_of_the_same_table_and_kind_and_only_that() {
    // A broken trigger of each kind: one line each, the trigger's, never the
    // trigger's and its write's.
    for (event, write) in [
        ("INSERT", "an insert into"),
        ("DELETE", "a delete from"),
        ("UPDATE OF a", "an update of"),
    ] {
        let change = format!(
            "CREATE TRIGGER fresh AFTER {event} ON t BEGIN INSERT INTO gone VALUES (1); END"
        );
        let (new, _) = asked(TWO, &change);
        names_one(&new, "fresh", "t", "main.gone");
        assert!(!new[0].contains(write), "{new:?}");
    }
    // Another kind of the same table: the new broken insert trigger is told, and so
    // is the update that a new trigger breaks by firing an old broken one.
    let setup = "CREATE TABLE t(a, b); \
                 CREATE TRIGGER old AFTER UPDATE OF b ON t BEGIN INSERT INTO gone VALUES (1); END";
    let change = "CREATE TRIGGER i AFTER INSERT ON t BEGIN INSERT INTO gone VALUES (1); END; \
                  CREATE TRIGGER fresh AFTER UPDATE OF a ON t BEGIN UPDATE t SET b = 1; END";
    let (new, _) = asked(setup, change);
    assert_eq!(new.len(), 2, "{new:?}");
    assert!(
        new.iter()
            .any(|line| line.contains("the trigger `i` on `t`"))
    );
    assert!(
        new.iter()
            .any(|line| line.contains("an update of `t` (setting `a`)"))
    );
    // The old trigger's line stands for its write in the notes as well.
    let mut db = file(setup);
    let lines = resolution(db.connection()).expect("asked").failing();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].contains("trigger `old` on `t`"), "{lines:?}");
}

/// A write that failed before the plan, under the names the plan gave, is old.
#[test]
fn a_write_that_failed_before_is_old_under_the_names_the_plan_gave() {
    let setup = "CREATE TABLE t(a DEFAULT (missing_function(1)), b)";
    let mut db = file(setup);
    let c = db.connection();
    let before = resolution(c).expect("before");
    c.execute_batch("ALTER TABLE t RENAME TO t2; ALTER TABLE t2 RENAME COLUMN b TO b2")
        .expect("the plan");
    let after = resolution(c).expect("after");
    let renamed = Renamed {
        tables: vec![("t".to_owned(), "t2".to_owned())],
        columns: vec![("t2".to_owned(), "b".to_owned(), "b2".to_owned())],
    };
    assert!(after.new_since(&before, &renamed).is_empty());
    // Negative: told nothing of the renames, the same statements are new, and
    // are one line for each kind of write of the table.
    let new = after.new_since(&before, &Renamed::default());
    assert!(
        new.iter()
            .any(|line| line.contains("an insert into `t2` does not compile after the plan")),
        "{new:?}"
    );
}

/// Hole 1 of the plan of round 2: a trigger whose statement fails with none of
/// its table's triggers cannot be judged. A child of a parent that is not there
/// has every write refused with enforcement on, a broken trigger hidden behind
/// it; the plan makes the parent and the trigger appears. It is neither new nor
/// clean: it is not compared.
#[test]
fn a_trigger_that_could_not_be_asked_before_is_not_compared_and_not_new() {
    let setup = "PRAGMA foreign_keys = ON; \
                 CREATE TABLE c(p REFERENCES p(id) ON DELETE CASCADE); \
                 CREATE TRIGGER cd AFTER DELETE ON c BEGIN INSERT INTO gone VALUES (1); END";
    let (new, not_compared) = asked(setup, "CREATE TABLE p(id integer PRIMARY KEY)");
    assert!(
        new.iter().all(|line| !line.contains("the trigger `cd`")),
        "{new:?}"
    );
    assert!(
        not_compared.iter().any(|line| line.contains("`cd` on `c`")),
        "{not_compared:?}"
    );
    // Negative: the trigger that was asked and clean before, and is broken by the
    // plan, is new.
    let (new, _) = asked(
        "CREATE TABLE c(p); CREATE TABLE h(n); \
         CREATE TRIGGER cd AFTER DELETE ON c BEGIN INSERT INTO h VALUES (1); END",
        "DROP TABLE h",
    );
    names_one(&new, "cd", "c", "main.h");
}

/// Hole 2: the writes of a view that does not resolve have no columns to ask. They
/// are unknown, which is not clean: once the plan mends the view, what fails is
/// not the plan's, and is said as not compared.
#[test]
fn the_writes_of_a_view_that_does_not_resolve_are_unknown_and_not_new_once_it_does() {
    let setup = "CREATE TABLE src(x, y); CREATE VIEW bv AS SELECT x, y FROM src; \
                 CREATE TABLE h(n); \
                 CREATE TRIGGER bv_old INSTEAD OF INSERT ON bv BEGIN INSERT INTO missing VALUES (1); END; \
                 DROP TABLE src";
    let mut db = file(setup);
    let found = resolution(db.connection()).expect("asked");
    assert_eq!(
        answer_of(&found, "bv", "insert", None),
        Before::Was(Written::RelationUnreadable),
        "{found:?}"
    );
    // Negative: no write of it is a failure (no question could be put).
    assert!(found.relations.failures().next().is_none(), "{found:?}");
    // Mended and nothing else: what is broken is the trigger, which could not be
    // asked, and its line stands for the write of its kind.
    let (new, not_compared) = asked(setup, "CREATE TABLE src(x, y)");
    assert!(new.is_empty(), "{new:?}");
    assert_eq!(not_compared.len(), 1, "{not_compared:?}");
    assert!(
        not_compared[0].contains("`bv_old` on `bv`"),
        "{not_compared:?}"
    );
    // Mended, and a write no trigger tells (a view with a trigger of another kind
    // that fails): the write could not be asked before, and is said as that.
    let setup = "CREATE TABLE src(x, y); CREATE VIEW bv AS SELECT x, y FROM src; \
                 CREATE TABLE h(n); \
                 CREATE TRIGGER bv_old INSTEAD OF DELETE ON bv BEGIN INSERT INTO h VALUES (1); END; \
                 DROP TABLE src";
    let (new, not_compared) = asked(
        setup,
        "CREATE TABLE src(x, y); \
         CREATE TRIGGER bv_new INSTEAD OF INSERT ON bv BEGIN INSERT INTO missing VALUES (1); END",
    );
    names_one(&new, "bv_new", "bv", "main.missing");
    assert!(not_compared.is_empty(), "{not_compared:?}");
}

/// A connection that may not write (the apply's, which only asks, DEC-2950.25)
/// cannot ask a trigger alone, and must not try: it keeps the writes, naming no
/// trigger, and changes nothing.
#[test]
fn a_connection_that_may_not_write_asks_the_writes_only_and_changes_nothing() {
    let mut db = file(&format!("{TWO}{OLD_UPDATE}{OTHER_UPDATE}"));
    let c = db.connection();
    c.execute_batch("PRAGMA query_only = ON")
        .expect("read only");
    let before = issued();
    let found = resolution(c).expect("asked");
    let lines = found.failing();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(
        lines[0].starts_with("an update of `t` (setting `a`) does not compile"),
        "{lines:?}"
    );
    // No trigger is asked alone, and none is dropped without a word: each the writes
    // do not prove is unknown by its name (neither failing nor new).
    assert!(
        found.relations.trigger_failures().next().is_none(),
        "{found:?}"
    );
    assert_eq!(
        trigger_of(&found, "t", "old"),
        BeforeTrigger::Was(Triggered::Unknown)
    );
    assert_eq!(issued(), before, "no schema statement was issued");
    assert_eq!(
        count(
            c,
            "SELECT count(*) FROM sqlite_schema WHERE type = 'trigger'"
        ),
        2
    );
    // Negative: where the writes compile nothing is charged, writing or not.
    let mut clean = file(&format!("{TWO}{OTHER_UPDATE}"));
    clean
        .connection()
        .execute_batch("PRAGMA query_only = ON")
        .expect("read only");
    assert!(resolution(clean.connection()).expect("asked").is_empty());
}

/// `asked` on a connection that may not write when it is asked: the changes are
/// made writable, the answers read-only, as an apply's transaction does.
fn asked_read_only(setup: &str, change: &str) -> Vec<String> {
    let mut db = file(setup);
    let c = db.connection();
    c.execute_batch("PRAGMA query_only = ON")
        .expect("read only");
    let before = resolution(c).expect("before");
    c.execute_batch("PRAGMA query_only = OFF")
        .expect("writable");
    c.execute_batch(change).expect("the plan");
    c.execute_batch("PRAGMA query_only = ON")
        .expect("read only");
    resolution(c)
        .expect("after")
        .new_since(&before, &Renamed::default())
}

/// Round 1 F3. A healthy trigger added beside an old broken one of the same write
/// is not the plan's on a connection that may not write: the write failed before
/// and fails after.
#[test]
fn a_read_only_connection_does_not_charge_a_healthy_trigger_for_an_old_break() {
    let setup =
        format!("{TWO}CREATE TRIGGER old AFTER INSERT ON t BEGIN INSERT INTO gone VALUES (1); END");
    let healthy = "CREATE TRIGGER fresh AFTER INSERT ON t BEGIN INSERT INTO h VALUES (1); END";
    assert_eq!(asked_read_only(&setup, healthy), Vec::<String>::new());
    // Negative: the write was clean and the plan breaks it.
    let new = asked_read_only(
        TWO,
        "CREATE TRIGGER fresh AFTER INSERT ON t BEGIN INSERT INTO gone VALUES (1); END",
    );
    assert_eq!(new.len(), 1, "{new:?}");
    assert!(
        new[0].starts_with("an insert into `t` does not compile"),
        "{new:?}"
    );
}

/// The stated limit of that path, which is also master's: with no trigger asked
/// alone, a second broken trigger of a write that already fails is not told. It
/// is told on every connection that may write.
#[test]
fn a_read_only_connection_cannot_tell_a_second_broken_trigger_of_one_write() {
    let setup =
        format!("{TWO}CREATE TRIGGER old AFTER INSERT ON t BEGIN INSERT INTO gone VALUES (1); END");
    let second = "CREATE TRIGGER fresh AFTER INSERT ON t BEGIN INSERT INTO missing VALUES (1); END";
    assert!(asked_read_only(&setup, second).is_empty());
    names_one(&asked(&setup, second).0, "fresh", "t", "main.missing");
}

/// What a cascade does to a parent's write, told as the parent's write: the
/// action compiles the child's trigger, and the engine names none of it. The key
/// is the statement, so a key of any kind, generated or not, is the update of
/// whatever column moves it.
#[test]
fn an_update_or_set_null_action_that_reaches_a_broken_child_trigger_is_reported() {
    let parent = "PRAGMA foreign_keys = ON; CREATE TABLE p(id integer PRIMARY KEY, x); ";
    let child = |action: &str, event: &str| {
        format!(
            "CREATE TABLE c(p REFERENCES p(id) {action}); \
             CREATE TRIGGER cu AFTER {event} ON c BEGIN INSERT INTO gone VALUES (1); END"
        )
    };
    let remake = |action: &str, event: &str| format!("DROP TABLE c; {}", child(action, event));
    for (before_action, after_action, event, write) in [
        (
            "",
            "ON UPDATE CASCADE",
            "UPDATE",
            "an update of `p` (setting `id`",
        ),
        ("", "ON DELETE SET NULL", "UPDATE", "a delete from `p`"),
        ("", "ON DELETE CASCADE", "DELETE", "a delete from `p`"),
    ] {
        let setup = format!("{parent}{}", child(before_action, event));
        let new = asked(&setup, &remake(after_action, event)).0;
        assert_eq!(new.len(), 1, "{after_action}: {new:?}");
        assert!(
            new[0].contains(write) && !new[0].contains("trigger `cu`"),
            "{new:?}"
        );
    }
    // Negatives: an action that compiles nothing of the child's, and a healthy child.
    for action in ["ON DELETE RESTRICT", "ON UPDATE NO ACTION", ""] {
        let setup = format!("{parent}{}", child("", "DELETE"));
        assert!(
            asked(&setup, &remake(action, "DELETE")).0.is_empty(),
            "{action}"
        );
    }
    let healthy = format!(
        "{parent}CREATE TABLE c(p REFERENCES p(id)); CREATE TABLE h(n); \
         CREATE TRIGGER cu AFTER DELETE ON c BEGIN INSERT INTO h VALUES (1); END"
    );
    let remade = "DROP TABLE c; CREATE TABLE c(p REFERENCES p(id) ON DELETE CASCADE ON UPDATE CASCADE); \
                  CREATE TRIGGER cu AFTER DELETE ON c BEGIN INSERT INTO h VALUES (1); END";
    assert!(asked(&healthy, remade).0.is_empty());
}

/// A key that no statement can set, or that names no parent, asks nothing of its
/// own and is no refusal: a table with no rowid, a primary key named by omission,
/// a generated key, a key to nothing, and a name that needs quoting.
#[test]
fn the_writes_make_no_refusal_of_their_own_for_any_kind_of_key() {
    let actions = "ON DELETE CASCADE ON UPDATE CASCADE";
    for setup in [
        format!(
            "CREATE TABLE p(id integer PRIMARY KEY, v) WITHOUT ROWID; CREATE TABLE c(p REFERENCES p(id) {actions})"
        ),
        format!(
            "CREATE TABLE p(id integer PRIMARY KEY, v) WITHOUT ROWID; CREATE TABLE c(p REFERENCES p {actions})"
        ),
        format!(
            "CREATE TABLE p(a, k AS (a + 1) STORED UNIQUE); CREATE TABLE c(p REFERENCES p(k) {actions})"
        ),
        format!(
            "CREATE TABLE p(id integer PRIMARY KEY, v); CREATE TABLE \"C d\"(p REFERENCES p(id) {actions})"
        ),
    ] {
        let mut db = file(&format!("PRAGMA foreign_keys = ON; {setup}"));
        let found = resolution(db.connection()).expect("asked");
        assert!(
            found.relations.failures().next().is_none(),
            "{setup}: {:?}",
            found.failing()
        );
    }
    // A key to nothing is the engine's refusal of each write of the child (with
    // enforcement on), told for the child alone and never for a parent that is
    // not there.
    let mut db = file(&format!(
        "PRAGMA foreign_keys = ON; CREATE TABLE c(p REFERENCES nowhere(id) {actions})"
    ));
    let found = resolution(db.connection()).expect("asked");
    assert!(
        found
            .relations
            .failures()
            .all(|failure| failure.table == "c"),
        "{found:?}"
    );
    // Negative: with a broken child trigger the delete is told on the generated-key
    // parent, and so is the update of the column the key is made of.
    let mut db = file(&format!(
        "PRAGMA foreign_keys = ON; CREATE TABLE p(a, k AS (a + 1) STORED UNIQUE); \
         CREATE TABLE c(p REFERENCES p(k) {actions}); \
         CREATE TRIGGER cd AFTER DELETE ON c BEGIN INSERT INTO gone VALUES (1); END; \
         CREATE TRIGGER cu AFTER UPDATE ON c BEGIN INSERT INTO gone VALUES (1); END"
    ));
    let lines = resolution(db.connection()).expect("asked").failing();
    assert!(
        lines
            .iter()
            .any(|line| line.starts_with("a delete from `p`")),
        "{lines:?}"
    );
    assert!(
        lines
            .iter()
            .any(|line| line.starts_with("an update of `p` (setting `a`)")),
        "{lines:?}"
    );
}

/// A parent's own healthy trigger is not blamed for a failure that comes from the
/// child, and a parent's own broken trigger is named: it fails alone.
#[test]
fn a_cascade_failure_blames_no_healthy_parent_trigger_and_a_broken_one_is_named() {
    let cascade = "PRAGMA foreign_keys = ON; CREATE TABLE p(id integer PRIMARY KEY); CREATE TABLE h(n); \
                   CREATE TABLE c(p REFERENCES p(id) ON DELETE CASCADE); \
                   CREATE TRIGGER cd AFTER DELETE ON c BEGIN INSERT INTO gone VALUES (1); END; ";
    let mut db = file(&format!(
        "{cascade}CREATE TRIGGER pd AFTER DELETE ON p BEGIN INSERT INTO h VALUES (1); END"
    ));
    let found = resolution(db.connection()).expect("asked");
    assert!(
        found
            .failing()
            .iter()
            .any(|line| line.starts_with("a delete from `p`")),
        "{:?}",
        found.failing()
    );
    assert!(
        !matches!(
            trigger_of(&found, "p", "pd"),
            BeforeTrigger::Was(Triggered::Failed(_))
        ),
        "a trigger that compiles with its siblings gone is not at fault: {found:?}"
    );
    // Its statement fails with none of its table's triggers (the child's), so it
    // cannot be judged: unknown, and not named.
    assert_eq!(
        trigger_of(&found, "p", "pd"),
        BeforeTrigger::Was(Triggered::Unknown),
        "{found:?}"
    );
    // Negative: its own delete trigger is broken and nothing cascades: one line, the
    // trigger's, and it stands for the write.
    let mut db = file(
        "CREATE TABLE p(id integer PRIMARY KEY); CREATE TABLE h(n); \
         CREATE TRIGGER pd AFTER DELETE ON p BEGIN INSERT INTO gone VALUES (1); END",
    );
    let lines = resolution(db.connection()).expect("asked").failing();
    assert!(
        lines.len() == 1 && lines[0].starts_with("trigger `pd` on `p`"),
        "{lines:?}"
    );
}

// Kept from the rounds of PR #3369: each is a row of the table of DEC-3347.1.

/// The isolation changes the schema of the connection it is given, which may be
/// the database's own inside an apply's transaction: afterwards the schema, its
/// version, the triggers and the transaction's own writes are as they were.
#[test]
fn the_isolation_leaves_schema_version_rows_and_the_transaction_as_found() {
    let mut db = file(&format!(
        "{TWO}{OLD_UPDATE}{OTHER_UPDATE}CREATE TABLE log(n)"
    ));
    let c = db.connection();
    let schema = |c: &Connection| {
        c.query(
            "SELECT type, name, tbl_name, sql FROM sqlite_schema ORDER BY name",
            &[],
        )
        .expect("schema")
        .iter()
        .map(|row| format!("{row:?}"))
        .collect::<Vec<_>>()
    };
    let version = |c: &Connection| count(c, "PRAGMA schema_version");
    c.execute_batch("BEGIN; INSERT INTO log VALUES (42)")
        .expect("a transaction");
    let (before_schema, before_version) = (schema(c), version(c));
    let found = resolution(c).expect("asked");
    assert_eq!(found.failing().len(), 1, "{:?}", found.failing());
    assert_eq!(schema(c), before_schema);
    assert_eq!(version(c), before_version);
    assert_eq!(count(c, "SELECT count(*) FROM log WHERE n = 42"), 1);
    c.execute_batch("ROLLBACK")
        .expect("the transaction is the caller's, and still open");
    assert_eq!(count(c, "SELECT count(*) FROM log"), 0);
}

/// An error in the middle of an isolation still rolls the savepoint back: the
/// guard is dropped by the early return, and nothing is left dropped or open. The
/// error is the engine's (a trigger that is not there), as one from the middle of
/// the real isolation would be.
#[test]
fn an_error_while_isolating_still_rolls_the_savepoint_back() {
    let mut db = file(&format!("{TWO}{OLD_UPDATE}{OTHER_UPDATE}"));
    let c = db.connection();
    let names = |c: &Connection| {
        count(
            c,
            "SELECT count(*) FROM sqlite_schema WHERE type = 'trigger'",
        )
    };
    assert_eq!(names(c), 2);
    let isolating = |c: &Connection| -> Result<(), DbError> {
        let _savepoint = super::Savepoint::open(c)?;
        c.execute_batch("DROP TRIGGER main.old")?;
        c.execute_batch("DROP TRIGGER main.missing")?;
        Ok(())
    };
    assert!(isolating(c).is_err());
    assert_eq!(names(c), 2, "the drop was rolled back");
    // No transaction was left open: one can begin, which it cannot inside one.
    c.execute_batch("BEGIN").expect("no savepoint is open");
    c.execute_batch("ROLLBACK").expect("rolls back");
    // The exit that reports: a rollback it cannot make is an error.
    let guard = super::Savepoint::open(c).expect("opens");
    c.execute_batch("RELEASE pbps_alone")
        .expect("released behind its back");
    assert!(guard.rollback().is_err());
    // Negative: the exit that succeeds leaves the triggers as found.
    let guard = super::Savepoint::open(c).expect("opens");
    c.execute_batch("DROP TRIGGER main.old").expect("drops");
    guard.rollback().expect("rolls back");
    assert_eq!(names(c), 2);
}

/// Finding 2. A write that has no trigger of its own reaches one through a
/// foreign-key action: the plan makes the key `ON DELETE CASCADE`, and a delete
/// from the parent, which compiled, now compiles the child's broken trigger.
#[test]
fn a_cascade_that_reaches_a_broken_child_trigger_is_reported_on_a_parent_with_an_insert_trigger() {
    let setup = "PRAGMA foreign_keys = ON; \
                 CREATE TABLE p(id integer PRIMARY KEY); CREATE TABLE c(p REFERENCES p(id)); \
                 CREATE TRIGGER pi AFTER INSERT ON p BEGIN SELECT 1; END; \
                 CREATE TRIGGER cd AFTER DELETE ON c BEGIN INSERT INTO gone VALUES (1); END";
    cascade_reports_the_parent_delete(setup);
}

/// The same with a parent that has no trigger at all: the previous rehearsal
/// asked a table only when it had a trigger, so this is the case it never asked.
#[test]
fn a_cascade_that_reaches_a_broken_child_trigger_is_reported_on_a_parent_with_no_trigger() {
    let setup = "PRAGMA foreign_keys = ON; \
                 CREATE TABLE p(id integer PRIMARY KEY); CREATE TABLE c(p REFERENCES p(id)); \
                 CREATE TRIGGER cd AFTER DELETE ON c BEGIN INSERT INTO gone VALUES (1); END";
    cascade_reports_the_parent_delete(setup);
}

fn cascade_reports_the_parent_delete(setup: &str) {
    let change = "DROP TABLE c; \
                  CREATE TABLE c(p REFERENCES p(id) ON DELETE CASCADE); \
                  CREATE TRIGGER cd AFTER DELETE ON c BEGIN INSERT INTO gone VALUES (1); END";
    let write = "EXPLAIN DELETE FROM main.p";
    let mut db = file(setup);
    assert_eq!(engine_says(&mut db, write), None, "worked before the plan");
    let before = resolution(db.connection()).expect("before");
    db.connection().execute_batch(change).expect("the plan");
    assert!(
        engine_says(&mut db, write).is_some_and(|said| said.contains("gone")),
        "fails after the plan, through the cascade"
    );
    let new = resolution(db.connection())
        .expect("after")
        .new_since(&before, &Renamed::default());
    assert!(
        new.iter().any(|line| line.contains('p')),
        "a delete from the parent that worked fails now, and the plan did it: {new:?}"
    );
}

/// Finding 4. A generated column named `rowid` shadows the rowid's name, and
/// cannot be set; the trigger `UPDATE OF rowid, a` fires for `a` all the same.
#[test]
fn a_trigger_listing_a_generated_column_named_rowid_and_a_real_one_is_asked_by_the_real_one() {
    let setup = "CREATE TABLE t(a, rowid AS (a + 1)); CREATE TABLE h(n)";
    let change =
        "CREATE TRIGGER g AFTER UPDATE OF rowid, a ON t BEGIN INSERT INTO h VALUES (1); END";
    let (new, not_compared) = asked(setup, change);
    assert!(
        new.is_empty() && not_compared.is_empty(),
        "{new:?} {not_compared:?}"
    );
    // Negative: a body that does not compile is still the plan's.
    let broken =
        "CREATE TRIGGER g AFTER UPDATE OF rowid, a ON t BEGIN INSERT INTO gone VALUES (1); END";
    assert!(asked(setup, broken).0.iter().any(|line| line.contains('g')));
}

/// Control for round 1 F1: where the old broken trigger is of **another event**,
/// the new trigger whose body fires it is told all the same, as the write that
/// fails: the statement is the key, whatever the triggers are.
#[test]
fn a_new_trigger_whose_body_fires_an_old_broken_trigger_of_another_event_is_the_plans_break() {
    let setup = "CREATE TABLE t(a, b); \
                 CREATE TRIGGER old AFTER INSERT ON t BEGIN INSERT INTO gone VALUES (1); END";
    let change =
        "CREATE TRIGGER fresh AFTER UPDATE OF a ON t BEGIN INSERT INTO t VALUES (1, 2); END";
    let new = asked(setup, change).0;
    assert_eq!(new.len(), 1, "{new:?}");
    assert!(
        new[0].starts_with("an update of `t` (setting `a`)") && !new[0].contains("fresh"),
        "{new:?}"
    );
}

/// Finding 4: a list that begins with a shadowed name goes on to the next name,
/// and one that holds only the shadowed name is asked of nothing.
#[test]
fn a_shadowed_rowid_name_in_a_list_is_skipped_for_the_next_name() {
    let setup = "CREATE TABLE t(a, rowid AS (a + 1)); CREATE TABLE h(n)";
    for list in ["rowid, a", "a, rowid", "ROWID, _rowid_, a"] {
        let change = format!(
            "CREATE TRIGGER g AFTER UPDATE OF {list} ON t BEGIN INSERT INTO h VALUES (1); END"
        );
        let (new, not_compared) = asked(setup, &change);
        assert!(new.is_empty() && not_compared.is_empty(), "{list}: {new:?}");
        let broken = format!(
            "CREATE TRIGGER g AFTER UPDATE OF {list} ON t BEGIN INSERT INTO gone VALUES (1); END"
        );
        assert_eq!(asked(setup, &broken).0.len(), 1, "{list}");
    }
    // Negative: the generated column's own alias is never asked, and no refusal is made of it.
    let only = "CREATE TRIGGER g AFTER UPDATE OF rowid ON t BEGIN INSERT INTO gone VALUES (1); END";
    let (new, _) = asked(setup, only);
    assert!(
        new.iter().all(|line| !line.contains("generated")),
        "{new:?}"
    );
}

/// Round 2, P1 1. A generated parent key moves when its inputs are set, and the
/// cascade then compiles the child's trigger: the probe sets the key itself,
/// which a generated column cannot be, and asks nothing.
#[test]
fn a_cascade_through_a_generated_parent_key_is_reported_by_the_update_of_its_input() {
    let setup = "PRAGMA foreign_keys = ON; CREATE TABLE p(x, k AS (x + 1) UNIQUE); \
                 CREATE TABLE c(p REFERENCES p(k)); \
                 CREATE TRIGGER cu AFTER UPDATE ON c BEGIN INSERT INTO gone VALUES (1); END";
    let change = "DROP TABLE c; CREATE TABLE c(p REFERENCES p(k) ON UPDATE CASCADE); \
                  CREATE TRIGGER cu AFTER UPDATE ON c BEGIN INSERT INTO gone VALUES (1); END";
    let write = "EXPLAIN UPDATE main.p SET x = 1";
    let mut db = file(setup);
    assert_eq!(engine_says(&mut db, write), None, "worked before the plan");
    let before = resolution(db.connection()).expect("before");
    db.connection().execute_batch(change).expect("the plan");
    assert!(
        engine_says(&mut db, write).is_some_and(|said| said.contains("gone")),
        "fails after the plan, through the cascade"
    );
    let new = resolution(db.connection())
        .expect("after")
        .new_since(&before, &Renamed::default());
    assert!(new.iter().any(|line| line.contains("`p`")), "{new:?}");
}

/// Round 2, P1 2. `UPDATE t SET a` fails before the plan and after it, through
/// the old `OF a` trigger's body and the broken `OF b` trigger: a healthy trigger
/// added `OF a` changes no write, and is not the plan's break.
#[test]
fn a_healthy_trigger_is_not_blamed_for_a_failure_that_goes_through_an_old_sibling() {
    let setup = "CREATE TABLE t(a, b); CREATE TABLE h(n); \
                 CREATE TRIGGER ta AFTER UPDATE OF a ON t BEGIN UPDATE t SET b = 1; END; \
                 CREATE TRIGGER tb AFTER UPDATE OF b ON t BEGIN INSERT INTO gone VALUES (1); END";
    let change = "CREATE TRIGGER fresh AFTER UPDATE OF a ON t BEGIN INSERT INTO h VALUES (1); END";
    let write = "EXPLAIN UPDATE main.t SET a = a";
    let mut db = file(setup);
    assert!(
        engine_says(&mut db, write).is_some(),
        "failed before the plan"
    );
    let before = resolution(db.connection()).expect("before");
    db.connection().execute_batch(change).expect("the plan");
    assert!(engine_says(&mut db, write).is_some(), "and fails after it");
    let new = resolution(db.connection())
        .expect("after")
        .new_since(&before, &Renamed::default());
    assert!(new.is_empty(), "{new:?}");
}

/// Round 2, P2 3. A write that fails for a reason of its own (a default calling a
/// missing function) fails before and after: a trigger added of another event
/// makes the table's insert asked for the first time, and the baseline is not a
/// clean answer.
#[test]
fn a_write_that_never_compiled_is_not_new_because_a_trigger_made_it_asked() {
    let setup = "CREATE TABLE t(a DEFAULT (missing_function(1)), b); CREATE TABLE h(n); \
                 CREATE TRIGGER d AFTER DELETE ON t BEGIN INSERT INTO h VALUES (1); END";
    let change = "CREATE TRIGGER i AFTER INSERT ON t BEGIN INSERT INTO h VALUES (1); END";
    let write = "EXPLAIN INSERT INTO main.t DEFAULT VALUES";
    let mut db = file(setup);
    assert!(
        engine_says(&mut db, write).is_some(),
        "failed before the plan"
    );
    let before = resolution(db.connection()).expect("before");
    db.connection().execute_batch(change).expect("the plan");
    assert!(engine_says(&mut db, write).is_some(), "and fails after it");
    let new = resolution(db.connection())
        .expect("after")
        .new_since(&before, &Renamed::default());
    assert!(new.is_empty(), "{new:?}");
}

/// Round 3 F1. A trigger on a TABLE whose body writes a read-only view makes the
/// table's own write fail with the words of a refusal as a view. Those words
/// are not the refusal of the table, and the plan that adds the trigger breaks
/// every application write of it.
#[test]
fn a_new_trigger_on_a_table_that_writes_a_read_only_view_is_the_plans_break() {
    let setup = format!("{TWO}CREATE VIEW v AS SELECT n FROM h");
    let change = "CREATE TRIGGER g AFTER INSERT ON t BEGIN INSERT INTO v VALUES (1); END";
    let (new, not_compared) = asked(&setup, change);
    names_one(&new, "g", "t", "cannot modify v because it is a view");
    assert!(not_compared.is_empty(), "{not_compared:?}");
    // The words name the view the trigger writes, and not the table.
    let mut db = file(&setup);
    db.connection().execute_batch(change).expect("the plan");
    let error = db
        .connection()
        .prepares("INSERT INTO main.t DEFAULT VALUES")
        .expect_err("the write fails now");
    assert!(super::refused_as_view(&error, "v"), "{error}");
    assert!(!super::refused_as_view(&error, "t"), "{error}");
    // On a connection that may not write, the write is told as the write.
    let lines = asked_read_only(&setup, change);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(
        lines[0].starts_with("an insert into `t` does not compile")
            && lines[0].contains("cannot modify v because it is a view"),
        "{lines:?}"
    );
    // Negative: a trigger on the table that writes a table is clean.
    let clean = "CREATE TRIGGER g AFTER INSERT ON t BEGIN INSERT INTO h VALUES (1); END";
    assert_eq!(asked(&setup, clean), (Vec::new(), Vec::new()));
}

/// Round 3 F1, on a view: an `INSTEAD OF` trigger whose body writes another
/// read-only view fails the view's write for that reason, and it is the trigger's.
/// The isolation asks it with the view's own refusal gone and keeps the other.
#[test]
fn an_instead_of_trigger_that_writes_another_read_only_view_is_the_plans_break() {
    let setup =
        format!("{TWO}CREATE VIEW v AS SELECT a, b FROM t; CREATE VIEW w AS SELECT n FROM h");
    let change = "CREATE TRIGGER g INSTEAD OF INSERT ON v BEGIN INSERT INTO w VALUES (1); END";
    let (new, not_compared) = asked(&setup, change);
    names_one(&new, "g", "v", "cannot modify w because it is a view");
    assert!(not_compared.is_empty(), "{not_compared:?}");
    let lines = asked_read_only(&setup, change);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(
        lines[0].starts_with("an insert into `v` does not compile"),
        "{lines:?}"
    );
    // Negative: the same trigger writing a table is clean.
    let clean = "CREATE TRIGGER g INSTEAD OF INSERT ON v BEGIN INSERT INTO h VALUES (1); END";
    assert_eq!(asked(&setup, clean), (Vec::new(), Vec::new()));
}

/// Round 3 F1, what is still no failure: a view with no trigger for a write is
/// refused as a view, and a trigger that fires for one kind of write, or for a
/// column an update does not set, leaves the others as refused as before.
#[test]
fn a_view_is_refused_only_the_writes_no_trigger_of_it_fires() {
    let view = format!("{TWO}CREATE VIEW v AS SELECT a, b FROM t");
    let mut bare = file(&view);
    assert!(resolution(bare.connection()).expect("asked").is_empty());
    let mut some = file(&format!(
        "{view}; CREATE TRIGGER g INSTEAD OF UPDATE OF a ON v BEGIN INSERT INTO h VALUES (1); END"
    ));
    assert!(resolution(some.connection()).expect("asked").is_empty());
    let (asked_sql, _) = costs(&mut some);
    assert!(!asked_sql.is_empty());
    // A write of a view that has a trigger for it and nothing else is asked, and
    // the isolation, where something else fails, still asks it with the owner's
    // own refusal gone.
    let broken = format!(
        "{view}; CREATE TRIGGER g INSTEAD OF INSERT ON v BEGIN INSERT INTO gone VALUES (1); END; \
         CREATE TRIGGER k INSTEAD OF DELETE ON v BEGIN INSERT INTO h VALUES (1); END"
    );
    let found = resolution(file(&broken).connection()).expect("asked");
    let lines = found.failing();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].contains("trigger `g` on `v`"), "{lines:?}");
}

const PARENT: &str = "PRAGMA foreign_keys = ON; \
    CREATE TABLE p(a PRIMARY KEY, b); CREATE TABLE c(x REFERENCES p(a) ON UPDATE CASCADE); \
    CREATE TABLE h(n); \
    CREATE TRIGGER child AFTER UPDATE ON c BEGIN INSERT INTO gone VALUES (1); END; \
    CREATE TRIGGER old AFTER UPDATE OF b ON p BEGIN INSERT INTO gone VALUES (1); END; ";

/// Round 3 F2. Updating the parent key `a` fails through the child's broken
/// trigger even with every asked trigger of the parent silent, and updating `b`
/// fails only through an old trigger of the parent: a new trigger listing both is
/// asked by `b`, in whichever order it lists them.
#[test]
fn a_trigger_is_asked_by_the_first_write_it_fires_that_compiles_with_every_asked_trigger_silent() {
    for list in ["a, b", "b, a", "B, A"] {
        let change = format!(
            "CREATE TRIGGER fresh AFTER UPDATE OF {list} ON p BEGIN INSERT INTO gone VALUES (2); END"
        );
        let (new, not_compared) = asked(PARENT, &change);
        let mine: Vec<_> = new.iter().filter(|l| l.contains("`fresh`")).collect();
        assert_eq!(mine.len(), 1, "{list}: {new:?}");
        assert!(not_compared.is_empty(), "{list}: {not_compared:?}");
    }
    // A trigger with no list is asked by any column that compiles.
    let change = "CREATE TRIGGER fresh AFTER UPDATE ON p BEGIN INSERT INTO gone VALUES (2); END";
    let (new, not_compared) = asked(PARENT, change);
    assert_eq!(
        new.iter().filter(|l| l.contains("`fresh`")).count(),
        1,
        "{new:?}"
    );
    assert!(not_compared.is_empty(), "{not_compared:?}");
    // Negative: where no write it fires compiles with every asked trigger silent (only the
    // parent key is listed) it is not compared, and not new.
    for change in [
        "CREATE TRIGGER fresh AFTER UPDATE OF a ON p BEGIN INSERT INTO gone VALUES (2); END",
        "CREATE TRIGGER fresh AFTER UPDATE OF a, a ON p BEGIN INSERT INTO gone VALUES (2); END",
    ] {
        let (new, not_compared) = asked(PARENT, change);
        assert!(new.iter().all(|l| !l.contains("`fresh`")), "{new:?}");
        assert!(not_compared.is_empty(), "{not_compared:?}");
        // It is unknown by its name: neither clean nor the plan's.
        let mut db = file(PARENT);
        db.connection().execute_batch(change).expect("the plan");
        let found = resolution(db.connection()).expect("asked");
        assert_eq!(
            trigger_of(&found, "p", "fresh"),
            BeforeTrigger::Was(Triggered::Unknown),
            "{found:?}"
        );
    }
    let only_key = "PRAGMA foreign_keys = ON; \
        CREATE TABLE p(a PRIMARY KEY) WITHOUT ROWID; CREATE TABLE c(x REFERENCES p(a) ON UPDATE CASCADE); \
        CREATE TRIGGER child AFTER UPDATE ON c BEGIN INSERT INTO gone VALUES (1); END";
    let (new, not_compared) = asked(
        only_key,
        "CREATE TRIGGER fresh AFTER UPDATE ON p BEGIN INSERT INTO gone VALUES (2); END",
    );
    assert!(new.iter().all(|l| !l.contains("`fresh`")), "{new:?}");
    assert!(not_compared.is_empty(), "{not_compared:?}");
}

/// Round 4 F1. A name of the rowid fires a trigger that has no `OF` list, as every
/// other column does, and fires a trigger that lists it and none that lists other
/// names (measured on the bundled engine, on a table and on a view).
#[test]
fn a_name_of_the_rowid_fires_a_trigger_with_no_list_and_one_that_lists_it() {
    let broken = |on: &str, head: &str| {
        let kind = if on == "v" { "INSTEAD OF" } else { "AFTER" };
        format!(
            "CREATE TABLE t(a); CREATE VIEW v AS SELECT a FROM t; \
             CREATE TRIGGER g {kind} UPDATE {head} ON {on} BEGIN INSERT INTO gone VALUES (1); END"
        )
    };
    for on in ["t", "v"] {
        let set = |name: &str| {
            format!(
                "UPDATE main.{on} SET {name} = {}",
                if on == "v" { "NULL" } else { "rowid" }
            )
        };
        let mut none = file(&broken(on, ""));
        for name in ["a", "rowid", "_rowid_", "oid"] {
            let sql = if name == "a" {
                format!("UPDATE main.{on} SET a = a")
            } else {
                set(name)
            };
            assert!(
                engine_says(&mut none, &sql).is_some_and(|words| words.contains("gone")),
                "{on}: no list: {sql}"
            );
        }
        // Negatives: a list of another name fires for neither the rowid nor, with
        // the rowid's name, a column.
        let mut other = file(&broken(on, "OF a"));
        assert!(
            engine_says(&mut other, &set("rowid")).is_none_or(|words| !words.contains("gone")),
            "{on}: OF a"
        );
        let mut rowid = file(&broken(on, "OF rowid"));
        assert!(
            engine_says(&mut rowid, &format!("UPDATE main.{on} SET a = a"))
                .is_none_or(|words| !words.contains("gone")),
            "{on}: OF rowid"
        );
    }
}

/// Round 4 F1, the reviewer's case. Every column update of the parent and the
/// update of its key fail already, through an old broken trigger with no list; a
/// new one with no list is asked by a name of the rowid, the only write that
/// compiles without the triggers.
#[test]
fn a_new_trigger_with_no_list_is_asked_by_a_name_of_the_rowid_when_no_column_will_do() {
    let setup = "PRAGMA foreign_keys = ON; \
        CREATE TABLE p(a UNIQUE); CREATE TABLE c(x REFERENCES p(a) ON UPDATE CASCADE); \
        CREATE TRIGGER child AFTER UPDATE ON c BEGIN INSERT INTO gone VALUES (1); END; \
        CREATE TRIGGER old AFTER UPDATE ON p BEGIN INSERT INTO gone VALUES (1); END";
    let change = "CREATE TRIGGER fresh AFTER UPDATE ON p BEGIN INSERT INTO gone VALUES (2); END";
    let (new, not_compared) = asked(setup, change);
    names_one(&new, "fresh", "p", "gone");
    assert!(not_compared.is_empty(), "{not_compared:?}");
    // Negative: a healthy one is clean.
    let healthy = "CREATE TRIGGER fresh AFTER UPDATE ON p BEGIN INSERT INTO c VALUES (2); END";
    assert_eq!(asked(setup, healthy), (Vec::new(), Vec::new()));
}

const GUARDED: &str = "CREATE TABLE t(a, b); CREATE TABLE h(n); \
    CREATE VIEW v AS SELECT a, b FROM t; \
    CREATE TRIGGER gu INSTEAD OF UPDATE ON v BEGIN INSERT INTO h VALUES (1); END; \
    CREATE TRIGGER gd INSTEAD OF DELETE ON v BEGIN INSERT INTO gone VALUES (1); END; ";

/// Round 4 F2 (fact A). A write that compiled on the schema as it is proves every
/// trigger it fires: the trigger is never asked alone, and so loses no sibling it
/// needs. The reviewer's case: an old broken `DELETE` trigger, and a new `INSERT`
/// trigger whose body updates the view through its `UPDATE` trigger.
#[test]
fn a_trigger_a_compiled_write_fires_is_not_asked_alone_and_loses_no_sibling() {
    let change = "CREATE TRIGGER gi INSTEAD OF INSERT ON v BEGIN UPDATE v SET a = 1; END";
    assert_eq!(asked(GUARDED, change), (Vec::new(), Vec::new()));
    // It is proved by the insert that compiled, so it is not even unknown.
    let mut db = file(GUARDED);
    db.connection().execute_batch(change).expect("the plan");
    let found = resolution(db.connection()).expect("asked");
    assert_eq!(
        trigger_of(&found, "v", "gi"),
        BeforeTrigger::Was(Triggered::Worked),
        "{found:?}"
    );
    // Negative: the same trigger with a body that does not compile is the plan's.
    let broken = "CREATE TRIGGER gi INSTEAD OF INSERT ON v BEGIN INSERT INTO gone VALUES (1); END";
    names_one(&asked(GUARDED, broken).0, "gi", "v", "gone");
}

/// Round 4 F2, as silencing reads it. Where every write that fires a trigger
/// fails on the schema as it is, the trigger is asked alone with its siblings
/// still doing what they did, so a body that writes the view finds the trigger
/// it needs and is clean; with none to find, the refusal is the trigger's.
#[test]
fn a_view_trigger_that_finds_the_sibling_it_needs_is_clean_beside_an_old_break() {
    // The insert fails already, through an old broken insert trigger, so the new
    // one cannot be proved; its body updates the view, and `gu` serves that.
    let setup = format!(
        "{GUARDED}CREATE TRIGGER gb INSTEAD OF INSERT ON v BEGIN INSERT INTO gone VALUES (1); END"
    );
    let change = "CREATE TRIGGER gi INSTEAD OF INSERT ON v BEGIN UPDATE v SET a = 1; END";
    let (new, not_compared) = asked(&setup, change);
    assert_eq!((new, not_compared), (Vec::new(), Vec::new()));
    let mut db = file(&setup);
    db.connection().execute_batch(change).expect("the plan");
    let found = resolution(db.connection()).expect("asked");
    assert_eq!(
        trigger_of(&found, "v", "gi"),
        BeforeTrigger::Was(Triggered::Worked),
        "{found:?}"
    );
    // The old break is still told, as the trigger it is.
    assert!(
        matches!(
            trigger_of(&found, "v", "gb"),
            BeforeTrigger::Was(Triggered::Failed(_))
        ),
        "{found:?}"
    );
    // Negative: with no update trigger at all, the refusal is the body's, and the
    // trigger is told.
    let bare = "CREATE TABLE t(a, b); CREATE VIEW v AS SELECT a, b FROM t; \
                CREATE TRIGGER gb INSTEAD OF INSERT ON v BEGIN INSERT INTO gone VALUES (1); END";
    names_one(
        &asked(bare, change).0,
        "gi",
        "v",
        "cannot modify v because it is a view",
    );
}

/// Round 6 P1: a view's only trigger, new, whose body deletes from the view with
/// no `INSTEAD OF DELETE` anywhere, is the engine's refusal and the trigger's own:
/// nothing was removed, so the answer is its.
#[test]
fn a_new_only_trigger_of_a_view_whose_body_needs_a_delete_trigger_is_the_plans_break() {
    let setup = "CREATE TABLE t(a, b); CREATE VIEW v AS SELECT a FROM t";
    let change = "DROP VIEW v; CREATE VIEW v AS SELECT a, b FROM t; \
                  CREATE TRIGGER x INSTEAD OF UPDATE OF b ON v BEGIN DELETE FROM v; END";
    let (new, _) = asked(setup, change);
    names_one(&new, "x", "v", "cannot modify v because it is a view");
    // Negative: beside a healthy `INSTEAD OF DELETE` the body compiles, and
    // beside a broken one the trigger is not the one that fails.
    let healthy = format!(
        "{change}; CREATE TABLE h(n); \
         CREATE TRIGGER d INSTEAD OF DELETE ON v BEGIN INSERT INTO h VALUES (1); END"
    );
    let (new, not_compared) = asked(setup, &healthy);
    assert!(new.is_empty(), "{new:?}");
    assert!(
        not_compared.iter().all(|line| !line.contains("`x`")),
        "{not_compared:?}"
    );
    let broken = format!(
        "{change}; CREATE TRIGGER d INSTEAD OF DELETE ON v BEGIN INSERT INTO gone VALUES (1); END"
    );
    let (new, _) = asked(setup, &broken);
    assert!(new.iter().all(|line| !line.contains("`x`")), "{new:?}");
}

/// Round 6: the refusal is the trigger's also when a sibling is there and does not
/// serve the body. A rule "a sibling was removed, so it is the removal's" would
/// pass this plan.
#[test]
fn a_new_trigger_of_a_view_is_refused_beside_a_sibling_that_does_not_serve_its_body() {
    let setup = "CREATE TABLE t(a, b); CREATE TABLE h(n); CREATE VIEW v AS SELECT a FROM t; \
                 CREATE TRIGGER s INSTEAD OF INSERT ON v BEGIN INSERT INTO h VALUES (1); END";
    let change = "DROP VIEW v; CREATE VIEW v AS SELECT a, b FROM t; \
                  CREATE TRIGGER s INSTEAD OF INSERT ON v BEGIN INSERT INTO h VALUES (1); END; \
                  CREATE TRIGGER x INSTEAD OF UPDATE OF b ON v BEGIN DELETE FROM v; END";
    let (new, _) = asked(setup, change);
    names_one(&new, "x", "v", "cannot modify v because it is a view");
}

/// What a silenced sibling makes possible is exactly what it did, its `UPDATE OF`
/// list included: one that lists `a` does not serve a write of `b`. (The sibling
/// is itself broken, so it is the one that is silenced.)
#[test]
fn a_silenced_sibling_serves_only_the_names_it_listed() {
    let setup = "CREATE TABLE t(a, b); CREATE TABLE h(n); CREATE VIEW v AS SELECT a, b FROM t; \
                 CREATE TRIGGER s INSTEAD OF UPDATE OF a ON v BEGIN INSERT INTO gone VALUES (1); END";
    let change = |list: &str| {
        format!(
            "DROP TRIGGER s; \
             CREATE TRIGGER s INSTEAD OF UPDATE {list} ON v BEGIN INSERT INTO gone VALUES (1); END; \
             CREATE TRIGGER x INSTEAD OF INSERT ON v BEGIN UPDATE v SET b = 1; END"
        )
    };
    let (new, _) = asked(setup, &change("OF a"));
    names_one(&new, "x", "v", "cannot modify v because it is a view");
    // Negative: a sibling that lists `b`, or no name, serves it, and the trigger is
    // not the one named (the old broken sibling now reaches the writes, told as such).
    for list in ["OF a, b", ""] {
        let (new, _) = asked(setup, &change(list));
        assert!(
            new.iter().all(|line| !line.contains("`x`")),
            "{list}: {new:?}"
        );
    }
}

/// Round 4 F2: a failing owner asks alone only the triggers none of whose writes
/// compiled. A table with a broken insert trigger and three healthy update
/// triggers asks the one.
#[test]
fn a_failing_owner_isolates_only_the_triggers_no_compiled_write_proves() {
    let mut setup = String::from(
        "CREATE TABLE t(a); CREATE TABLE h(n); \
         CREATE TRIGGER bad AFTER INSERT ON t BEGIN INSERT INTO gone VALUES (1); END; ",
    );
    for i in 0..3 {
        setup.push_str(&format!(
            "CREATE TRIGGER u{i} AFTER UPDATE ON t BEGIN INSERT INTO h VALUES ({i}); END; "
        ));
    }
    let mut db = file(&setup);
    let (asked, changed) = costs(&mut db);
    // t: 2 + 1 + 3, h: 2 + 1 + 3, then the insert once with none and once with
    // the broken trigger; no healthy trigger is asked.
    assert_eq!(asked.len(), 12 + 2, "{asked:?}");
    // The savepoint, the one trigger no write proves made to do nothing, then
    // made again, dropped and made to do nothing again, the rollback: the three
    // healthy ones are left as they are.
    assert_eq!(changed, 1 + 2 + 4 + 1);
    let found = resolution(db.connection()).expect("asked");
    assert_eq!(found.failing().len(), 1, "{:?}", found.failing());
    // Negative: an owner whose writes fail for a reason of their own and whose
    // only trigger no write fires (it lists a name the table has not) has
    // nothing to ask alone, and makes no schema statement.
    let mut none = file(
        "PRAGMA foreign_keys = ON; CREATE TABLE c(x REFERENCES nowhere(id)); \
         CREATE TRIGGER never AFTER UPDATE OF nope ON c BEGIN SELECT 1; END",
    );
    let (_, changed) = costs(&mut none);
    assert_eq!(changed, 0);
    assert!(
        !resolution(none.connection())
            .expect("asked")
            .failing()
            .is_empty()
    );
}

/// What `change` newly breaks and leaves not compared, the plan renaming `renamed`.
fn asked_renamed(setup: &str, change: &str, renamed: &Renamed) -> (Vec<String>, Vec<String>) {
    let mut db = file(setup);
    let c = db.connection();
    let before = resolution(c).expect("before");
    c.execute_batch(change).expect("the plan");
    let after = resolution(c).expect("after");
    (
        after.new_since(&before, renamed),
        after.not_compared(&before, renamed),
    )
}

const BROKEN_NO_LIST: &str = "CREATE TABLE t(a); CREATE TABLE h(n); \
    CREATE TRIGGER old AFTER UPDATE ON t BEGIN INSERT INTO gone VALUES (1); END; ";

/// Round 5 F1. A name the plan adds was not asked before it, and an answer that is
/// absent reads as clean only for what was asked. The write to the new column
/// fails as the old one did, through the trigger that was already broken: there is
/// no answer from before to say it worked. Nothing is new, and the write is noted.
#[test]
fn a_column_the_plan_adds_is_not_a_write_that_worked_before() {
    let noted = |not_compared: &[String]| {
        assert_eq!(not_compared.len(), 1, "{not_compared:?}");
        assert!(
            not_compared[0].starts_with("an update of `t` (setting `b`) does not compile"),
            "{not_compared:?}"
        );
    };
    // The reviewer's case.
    let (new, not_compared) = asked(BROKEN_NO_LIST, "ALTER TABLE t ADD COLUMN b TEXT");
    assert!(new.is_empty(), "{new:?}");
    noted(&not_compared);
    // A new broken trigger of the new column is the plan's, by its name.
    let (new, not_compared) = asked(
        BROKEN_NO_LIST,
        "ALTER TABLE t ADD COLUMN b; \
         CREATE TRIGGER nb AFTER UPDATE OF b ON t BEGIN INSERT INTO gone VALUES (2); END",
    );
    names_one(&new, "nb", "t", "gone");
    assert!(not_compared.is_empty(), "{not_compared:?}");
    // A new healthy trigger of it is nothing.
    let (new, not_compared) = asked(
        BROKEN_NO_LIST,
        "ALTER TABLE t ADD COLUMN b; \
         CREATE TRIGGER ok AFTER UPDATE OF b ON t BEGIN INSERT INTO h VALUES (1); END",
    );
    assert!(new.is_empty(), "{new:?}");
    noted(&not_compared);
    // A column that existed and worked, now failing, is the plan's.
    let (new, _) = asked(
        "CREATE TABLE t(a, b)",
        "CREATE TRIGGER nb AFTER UPDATE OF b ON t BEGIN INSERT INTO gone VALUES (2); END",
    );
    names_one(&new, "nb", "t", "gone");
    // A rename carries the answer of the old name: the write failed before.
    let renamed = Renamed {
        tables: Vec::new(),
        columns: vec![("t".into(), "a".into(), "b".into())],
    };
    // (The engine refuses `ALTER TABLE` on a table with a broken trigger, so the
    // plan is a rebuild of the table that keeps the trigger.)
    let rebuilt = "DROP TABLE t; CREATE TABLE t(b); \
        CREATE TRIGGER old AFTER UPDATE ON t BEGIN INSERT INTO gone VALUES (1); END";
    let (new, not_compared) = asked_renamed(BROKEN_NO_LIST, rebuilt, &renamed);
    assert!(
        new.is_empty() && not_compared.is_empty(),
        "{new:?} {not_compared:?}"
    );
    // The same rename with a new broken trigger: named by T, and an insert that
    // worked and does not now is new.
    let (new, _) = asked_renamed(
        BROKEN_NO_LIST,
        &format!(
            "{rebuilt}; CREATE TRIGGER ni AFTER INSERT ON t BEGIN INSERT INTO gone VALUES (2); END"
        ),
        &renamed,
    );
    names_one(&new, "ni", "t", "gone");
    // A table the plan makes has nothing asked before: all of it is the plan's.
    let (new, not_compared) = asked(
        "PRAGMA foreign_keys = ON; CREATE TABLE t(a)",
        "CREATE TABLE n(x REFERENCES nowhere(id))",
    );
    assert!(
        new.iter()
            .any(|line| line.starts_with("an insert into `n`"))
            && new.iter().any(|line| line.starts_with("an update of `n`")),
        "{new:?}"
    );
    assert!(not_compared.is_empty(), "{not_compared:?}");
}

/// Round 5 F1: a table rebuilt from `WITHOUT ROWID` to a rowid table has names of
/// the rowid that were not asked before; the old trigger's failure is not theirs.
#[test]
fn the_rowid_names_a_rebuild_adds_are_not_writes_that_worked_before() {
    let setup = "CREATE TABLE t(a PRIMARY KEY) WITHOUT ROWID; \
        CREATE TRIGGER old AFTER UPDATE ON t BEGIN INSERT INTO gone VALUES (1); END";
    let rebuild = "DROP TABLE t; CREATE TABLE t(a PRIMARY KEY); \
        CREATE TRIGGER old AFTER UPDATE ON t BEGIN INSERT INTO gone VALUES (1); END";
    let (new, not_compared) = asked(setup, rebuild);
    assert!(new.is_empty(), "{new:?}");
    assert_eq!(not_compared.len(), 1, "{not_compared:?}");
    assert!(
        not_compared[0].contains("`rowid`") && not_compared[0].contains("`oid`"),
        "{not_compared:?}"
    );
}

/// Round 5 F1, what a connection that may not write cannot do: the trigger of a
/// column the plan adds is not named, since no trigger is asked alone. The
/// writable connection names it. **Round 9 changed the rest**: this was a stated
/// limit (the write was noted, not new), and master refused the plan. A write of
/// the same kind (an update of `a`) worked before the plan, so a new name that
/// fails is the plan's (rule R), and that needs no connection that can write: the
/// write is refused there too, on its own words.
#[test]
fn on_a_connection_that_may_not_write_a_new_column_with_a_new_broken_trigger_is_refused_by_its_write()
 {
    let setup = "CREATE TABLE t(a); CREATE TABLE h(n); \
        CREATE TRIGGER fine AFTER UPDATE OF a ON t BEGIN INSERT INTO h VALUES (1); END";
    let change = "ALTER TABLE t ADD COLUMN b; \
        CREATE TRIGGER nb AFTER UPDATE OF b ON t BEGIN INSERT INTO gone VALUES (2); END";
    let read_only = asked_read_only(setup, change);
    assert_eq!(read_only.len(), 1, "{read_only:?}");
    assert!(
        read_only[0].starts_with("an update of `t` (setting `b`)")
            && !read_only[0].contains("`nb`"),
        "{read_only:?}"
    );
    names_one(&asked(setup, change).0, "nb", "t", "gone");
    // Negative: a new broken trigger of a column that was asked before is new on
    // either connection.
    let on_a = "CREATE TRIGGER nb AFTER UPDATE OF a ON t BEGIN INSERT INTO gone VALUES (2); END";
    assert_eq!(asked_read_only(setup, on_a).len(), 1);
}

/// Round 5 F2. A view named like the end of the engine's sentence is not the
/// owner: a trigger of `v` that writes `v because it is a view copy` meets
/// `cannot modify v because it is a view copy because it is a view`. With an old
/// broken insert trigger beside it, the write is old and only the isolation can
/// say that the new trigger is the plan's.
#[test]
fn a_view_named_like_the_end_of_the_refusal_is_not_the_owner() {
    let setup = "CREATE TABLE t(a); CREATE TABLE h(n); CREATE VIEW v AS SELECT a FROM t; \
        CREATE VIEW \"v because it is a view copy\" AS SELECT n FROM h; \
        CREATE TRIGGER old INSTEAD OF INSERT ON v BEGIN INSERT INTO gone VALUES (1); END";
    let change = "CREATE TRIGGER g INSTEAD OF INSERT ON v \
        BEGIN INSERT INTO \"v because it is a view copy\" VALUES (1); END";
    let (new, _) = asked(setup, change);
    names_one(
        &new,
        "g",
        "v",
        "v because it is a view copy because it is a view",
    );
    // The words of the owner's own refusal, whole, are the owner's.
    let mut db = file("CREATE TABLE t(a); CREATE VIEW v AS SELECT a FROM t");
    let error = db
        .connection()
        .prepares("INSERT INTO main.v DEFAULT VALUES")
        .expect_err("refused");
    assert!(super::refused_as_view(&error, "v"));
    assert!(!super::refused_as_view(
        &error,
        "v because it is a view copy"
    ));
}

/// Round 5 F2: a name with a quote, a space and capitals is printed as it is, and
/// the owner is still known by it.
#[test]
fn a_view_with_a_quote_a_space_and_capitals_is_refused_by_its_whole_name() {
    let odd = r#"My "Odd" View"#;
    let quoted = odd.replace('"', "\"\"");
    let setup = format!("CREATE TABLE t(a); CREATE VIEW \"{quoted}\" AS SELECT a FROM t");
    let mut db = file(&setup);
    assert!(resolution(db.connection()).expect("asked").is_empty());
    // Negative: a trigger of a table that writes it is the plan's.
    let change = format!(
        "CREATE TRIGGER g AFTER INSERT ON t BEGIN INSERT INTO \"{quoted}\" VALUES (1); END"
    );
    let (new, _) = asked(&setup, &change);
    names_one(&new, "g", "t", odd);
}

/// Round 5 F1: the answer of a column carries through its rename on a connection
/// that may not write, where the write is all there is to compare: the column
/// `b` was `a`, which worked, so a new broken trigger that breaks it is new.
#[test]
fn a_renamed_column_was_asked_under_its_old_name() {
    let setup = "CREATE TABLE t(a)";
    let plan = "DROP TABLE t; CREATE TABLE t(b); \
        CREATE TRIGGER nb AFTER UPDATE OF b ON t BEGIN INSERT INTO gone VALUES (2); END";
    let renamed = Renamed {
        tables: Vec::new(),
        columns: vec![("t".into(), "a".into(), "b".into())],
    };
    let mut db = file(setup);
    let c = db.connection();
    c.execute_batch("PRAGMA query_only = ON")
        .expect("read only");
    let before = resolution(c).expect("before");
    c.execute_batch("PRAGMA query_only = OFF")
        .expect("writable");
    c.execute_batch(plan).expect("the plan");
    c.execute_batch("PRAGMA query_only = ON")
        .expect("read only");
    let after = resolution(c).expect("after");
    let new = after.new_since(&before, &renamed);
    assert_eq!(new.len(), 1, "{new:?}");
    assert!(
        new[0].starts_with("an update of `t` (setting `b`)"),
        "{new:?}"
    );
    // Negative: the same plan not saying it renames asks nothing of `b` before. **Round
    // 9 changed what that means**: the write was a note, and now the update of `t`
    // worked before the plan (its column `a`), so a new name `b` that fails is the
    // plan's, whether or not it was a rename.
    assert!(after.not_compared(&before, &Renamed::default()).is_empty());
    let unsaid = after.new_since(&before, &Renamed::default());
    assert_eq!(unsaid.len(), 1, "{unsaid:?}");
}

/// A resolution holding `found` and nothing asked.
fn resolved(found: Vec<Unresolved>) -> Resolution {
    Resolution {
        found,
        ..Resolution::default()
    }
}

/// Round 7 P1: a trigger on a shadow table of an FTS5 table fires when the table
/// is written, and a plan that breaks its body must be refused. A write to the
/// virtual table compiles none of its triggers (measured: it fails only when run),
/// so the shadow table is asked by a direct write.
#[test]
fn a_trigger_on_a_shadow_table_is_rehearsed_like_any_other() {
    let setup = "CREATE VIRTUAL TABLE ft USING fts5(body); CREATE TABLE audit(id); \
                 CREATE TRIGGER g AFTER INSERT ON ft_content BEGIN INSERT INTO audit VALUES (new.id); END";
    let mut db = file(setup);
    let c = db.connection();
    let before = resolution(c).expect("before");
    assert!(before.failing().is_empty(), "{:?}", before.failing());
    c.execute_batch("ALTER TABLE audit ADD COLUMN n")
        .expect("the plan");
    let after = resolution(c).expect("after");
    let new = after.new_since(&before, &Renamed::default());
    names_one(
        &new,
        "g",
        "ft_content",
        "has 2 columns but 1 values were supplied",
    );
    // Negative: a plan that leaves `audit` as it is breaks nothing, and the virtual
    // table's own writes are asked and compile.
    let same = resolution(c).expect("same");
    assert!(same.new_since(&after, &Renamed::default()).is_empty());
    assert!(after.failing().iter().all(|line| !line.contains("`ft`")));
}

/// plan-r7 (3): no stored trigger vanishes. A trigger with a broken body, on an
/// owner of every kind that can own one, for every event, on a connection that may
/// write and on one that may not, is a finding or recorded unknown by its name.
/// **And each is answered as it should be** (#3458): `trigger_was` answers `Worked`
/// for any listed trigger with no recorded answer, so "it is there" would pass a
/// broken trigger that was silently taken for working. The answers are: `Worked`
/// for the dormant trigger (`UPDATE OF nope`) and for it only, `Failed` for one
/// that fires and is asked alone, and `Unknown` for one that fires and cannot be
/// asked alone (a connection that may not write). Measured on all five owners.
#[test]
fn no_stored_trigger_is_dropped_without_a_record() {
    // (setup, owner, a column of it, whether a rowid name exists, instead-of)
    let owners: [(&str, &str, &str, bool, bool); 5] = [
        ("CREATE TABLE o(a, b)", "o", "a", true, false),
        (
            "CREATE TABLE b0(a, b); CREATE VIEW o AS SELECT a, b FROM b0",
            "o",
            "a",
            true,
            true,
        ),
        (
            "CREATE TABLE o(a PRIMARY KEY, b) WITHOUT ROWID",
            "o",
            "a",
            false,
            false,
        ),
        (
            "CREATE VIRTUAL TABLE ft USING fts5(x)",
            "ft_content",
            "c0",
            true,
            false,
        ),
        (
            "CREATE VIRTUAL TABLE rt USING rtree(id, lo, hi)",
            "rt_node",
            "data",
            true,
            false,
        ),
    ];
    let mut wrong = Vec::new();
    for (setup, owner, column, rowid, instead) in owners {
        let timing = if instead { "INSTEAD OF" } else { "AFTER" };
        let mut events = vec![
            "INSERT".to_owned(),
            "DELETE".to_owned(),
            "UPDATE".to_owned(),
            format!("UPDATE OF {column}"),
            "UPDATE OF nope".to_owned(),
        ];
        if rowid {
            events.push("UPDATE OF rowid".to_owned());
        }
        for event in &events {
            for only in [false, true] {
                let trigger = format!(
                    "CREATE TRIGGER g {timing} {event} ON {owner} BEGIN INSERT INTO gone VALUES (1); END"
                );
                let mut db = file(&format!("{setup}; {trigger}"));
                if only {
                    db.connection()
                        .execute_batch("PRAGMA query_only = ON")
                        .expect("read only");
                }
                let found = resolution(db.connection()).expect("asked");
                let expected = if event == "UPDATE OF nope" {
                    "Worked"
                } else if only {
                    "Unknown"
                } else {
                    "Failed"
                };
                let got = match trigger_of(&found, owner, "g") {
                    BeforeTrigger::Was(Triggered::Failed(words)) if words == NO_TABLE => "Failed",
                    BeforeTrigger::Was(Triggered::Failed(_)) => "Failed (other words)",
                    BeforeTrigger::Was(Triggered::Worked) => "Worked",
                    BeforeTrigger::Was(Triggered::Unknown) => "Unknown",
                    BeforeTrigger::NoSuchTrigger => "dropped",
                };
                if got != expected {
                    wrong.push(format!(
                        "{owner} {event} query_only={only}: {got}, not {expected}"
                    ));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "answered wrongly: {wrong:#?}");
}

/// plan-r7: a relation of the listing that cannot be asked is recorded by its
/// name, and not passed as clean: a virtual table whose module is missing has no
/// columns to read.
#[test]
fn a_relation_whose_columns_cannot_be_read_is_recorded_unknown_by_its_name() {
    let mut db = file("CREATE TABLE t(a)");
    let c = db.connection();
    let version = c.query("PRAGMA schema_version", &[]).expect("version")[0]
        .integer(0)
        .expect("a number");
    c.execute_batch(&format!(
        "PRAGMA writable_schema = ON; \
         INSERT INTO sqlite_schema(type, name, tbl_name, rootpage, sql) \
         VALUES ('table', 'vx', 'vx', 0, 'CREATE VIRTUAL TABLE vx USING nomodule(a)'); \
         PRAGMA schema_version = {}; PRAGMA writable_schema = OFF",
        version + 1
    ))
    .expect("a relation of a module that is not there");
    let found = resolution(c).expect("asked");
    assert_eq!(
        answer_of(&found, "vx", "insert", None),
        Before::Was(Written::RelationUnreadable),
        "{found:?}"
    );
}

/// plan-r7: a module with no way to write refuses every write to its table, and
/// that is the kind's answer and not a failure; a trigger of another table that
/// writes it is one, and its words name the table it refuses.
#[test]
fn a_read_only_virtual_table_refuses_by_its_kind_and_a_trigger_that_writes_it_fails() {
    let setup = "CREATE TABLE t(a); CREATE VIRTUAL TABLE ft USING fts5(body); \
                 CREATE VIRTUAL TABLE v USING fts5vocab(ft, 'row')";
    let mut db = file(setup);
    let c = db.connection();
    let before = resolution(c).expect("before");
    assert!(
        before.is_empty() && before.failing().is_empty(),
        "{before:?}"
    );
    c.execute_batch(
        "CREATE TRIGGER g AFTER INSERT ON t BEGIN INSERT INTO v VALUES ('x', 1, 1); END",
    )
    .expect("the plan");
    let after = resolution(c).expect("after");
    let new = after.new_since(&before, &Renamed::default());
    assert!(
        new.iter()
            .any(|line| line.contains("table v may not be modified")),
        "{new:?}"
    );
}

/// Round 8 D1, as #3379 keeps it: a write is looked up as it was before the plan
/// only if it fails after it, and then **backwards** through the renames, for that
/// write alone. A healthy plan, whatever it renames, looks up nothing and names
/// nothing forward (measured: 500 tables of 30 columns with 1,000 renamed columns
/// took 135 ms in debug for nothing, and 64 ms for one broken table, which named
/// 17,000 parts).
#[test]
fn what_was_asked_is_named_after_a_plan_only_for_a_write_that_needs_it() {
    let mut db = file("CREATE TABLE t(a, b); CREATE TABLE audit(id)");
    let c = db.connection();
    let before = resolution(c).expect("before");
    assert!(before.found.is_empty() && before.relations != Default::default());
    let named = || super::RENAMED_PARTS.with(std::cell::Cell::get);
    let answered = || super::answer::ANSWERED.with(std::cell::Cell::get);
    let mut renamed = Renamed::default();
    for i in 0..50 {
        renamed
            .columns
            .push(("t".into(), format!("z{i}"), format!("y{i}")));
    }
    let (start, looked) = (named(), answered());
    assert!(
        resolution(c)
            .expect("same")
            .new_since(&before, &renamed)
            .is_empty()
    );
    assert_eq!(named() - start, 0, "a healthy plan names nothing it asked");
    assert_eq!(answered() - looked, 0, "and looks nothing up");
    // Negative: a trigger the plan breaks needs the baseline of its write.
    c.execute_batch("CREATE TRIGGER g AFTER UPDATE ON t BEGIN INSERT INTO gone VALUES (1); END")
        .expect("plan");
    let after = resolution(c).expect("after");
    let (start, looked) = (named(), answered());
    let new = after.new_since(&before, &renamed);
    assert!(new.iter().any(|line| line.contains("`g`")), "{new:?}");
    // The expectation of this count changed with the form (it was the whole of
    // what was asked, once): now only the writes that fail are looked up, each
    // once, and nothing is mapped forward.
    assert_eq!(named() - start, 0, "nothing is mapped forward");
    assert_eq!(answered() - looked, after.relations.failures().count());
    assert_eq!(
        answered() - looked,
        5,
        "the update of a, b and the three rowid names"
    );
}

/// Round 8 C: columns of one table share a line only when the engine gave the
/// same reason. Two unique parent columns, each cascading into a child whose
/// trigger names another missing table, fail for two reasons.
#[test]
fn updates_that_fail_for_different_reasons_are_told_each_with_its_own() {
    let schema = "CREATE TABLE p(a UNIQUE, b UNIQUE, c); \
        CREATE TABLE c1(x REFERENCES p(a) ON UPDATE CASCADE); \
        CREATE TABLE c2(y REFERENCES p(b) ON UPDATE CASCADE)";
    let broken = "CREATE TRIGGER ga AFTER UPDATE ON c1 BEGIN INSERT INTO nogA VALUES (1); END; \
                  CREATE TRIGGER gb AFTER UPDATE ON c2 BEGIN INSERT INTO nogB VALUES (1); END";
    let mut db = file(schema);
    let c = db.connection();
    let before = resolution(c).expect("before");
    c.execute_batch(broken).expect("plan");
    let after = resolution(c).expect("after");
    let only_p = |lines: Vec<String>| -> Vec<String> {
        lines
            .into_iter()
            .filter(|line| line.contains("update of `p`"))
            .collect()
    };
    for lines in [
        only_p(after.failing()),
        only_p(after.new_since(&before, &Renamed::default())),
    ] {
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert!(
            lines[0].contains("(setting `a`)") && lines[0].contains("nogA"),
            "{lines:?}"
        );
        assert!(
            lines[1].contains("(setting `b`)") && lines[1].contains("nogB"),
            "{lines:?}"
        );
    }
    // Negative: one reason for both is still one line naming both, in the order
    // the columns were asked.
    let mut db = file(
        "CREATE TABLE p(a UNIQUE, b UNIQUE, c); \
         CREATE TABLE c1(x REFERENCES p(a) ON UPDATE CASCADE, y REFERENCES p(b) ON UPDATE CASCADE); \
         CREATE TRIGGER ga AFTER UPDATE ON c1 BEGIN INSERT INTO nogA VALUES (1); END",
    );
    let lines = only_p(resolution(db.connection()).expect("same").failing());
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].contains("(setting `a`, `b`)"), "{lines:?}");
}

/// Round 8 C: a trigger's line stands for a write only in the trigger's own
/// words. A table with two reasons and one new trigger that explains one of
/// them keeps the line of the other.
#[test]
fn a_new_trigger_stands_in_only_for_the_write_failing_in_its_words() {
    let schema = "CREATE TABLE t(a UNIQUE, b); \
        CREATE TABLE c1(x REFERENCES t(a) ON UPDATE CASCADE)";
    let mut db = file(schema);
    let c = db.connection();
    let before = resolution(c).expect("before");
    c.execute_batch(
        "CREATE TRIGGER ga AFTER UPDATE ON c1 BEGIN INSERT INTO nogA VALUES (1); END; \
         CREATE TRIGGER gb AFTER UPDATE OF b ON t BEGIN INSERT INTO nogB VALUES (1); END",
    )
    .expect("plan");
    let new = resolution(c)
        .expect("after")
        .new_since(&before, &Renamed::default());
    let of_t: Vec<_> = new
        .iter()
        .filter(|line| line.contains("update of `t`"))
        .collect();
    // `b` fails in the words of `gb`, which its own line tells; `a` fails in the
    // words of `ga`, a trigger of another table, and keeps its line.
    assert_eq!(of_t.len(), 1, "{new:?}");
    assert!(
        of_t[0].contains("(setting `a`)") && of_t[0].contains("nogA"),
        "{new:?}"
    );
    assert!(
        new.iter()
            .any(|line| line.contains("the trigger `gb` on `t`")),
        "{new:?}"
    );
}

/// Round 9 (#3347), rule R. **A failing write of a name the plan adds is the plan's
/// when a write of the same kind on the same table worked before the plan**: the
/// answer of before is the pair (table, kind) under the plan's names, and it
/// "worked" when no write of that kind on that table failed or could not be asked.
/// Otherwise the write is a note, as before. A name that did not exist can only
/// fail for something that mentions it, and if every other update compiled, that
/// is not an old trigger without a list (it breaks every name).
const OLD_INSERT: &str = "CREATE TABLE t(a); \
    CREATE TRIGGER old AFTER INSERT ON t BEGIN INSERT INTO gone VALUES (1); END";

/// Round 9 P1: the isolation silences the old sibling (same relation), so the new
/// trigger reads clean, and the update of the new column was only a note. The line
/// names the write and the engine's words and claims no trigger.
#[test]
fn a_new_column_whose_update_a_new_trigger_routes_into_an_old_break_is_the_plans() {
    let change = "ALTER TABLE t ADD COLUMN b; \
        CREATE TRIGGER n AFTER UPDATE OF b ON t BEGIN INSERT INTO t(a) VALUES (1); END";
    let (new, not_compared) = asked(OLD_INSERT, change);
    assert_eq!(
        new,
        [
            "an update of `t` (setting `b`) does not compile after the plan, though it did not fail \
          before it: no such table: main.gone"
        ],
        "{not_compared:?}"
    );
    assert!(not_compared.is_empty() && !new[0].contains("trigger"));
    // Negative: where updates of the table already failed (an old trigger without a
    // list breaks every name), the new name is not told as the plan's.
    let (new, not_compared) = asked(BROKEN_NO_LIST, "ALTER TABLE t ADD COLUMN b");
    assert!(
        new.is_empty() && not_compared.len() == 1,
        "{new:?} {not_compared:?}"
    );
}

/// Two new triggers of the new column each reach the break: one line, the write.
/// A column with no trigger of it is clean: nothing fails.
#[test]
fn two_new_triggers_into_an_old_break_are_one_refusal_and_no_trigger_is_clean() {
    let (new, _) = asked(
        OLD_INSERT,
        "ALTER TABLE t ADD COLUMN b; \
         CREATE TRIGGER n1 AFTER UPDATE OF b ON t BEGIN INSERT INTO t(a) VALUES (1); END; \
         CREATE TRIGGER n2 AFTER UPDATE OF b ON t BEGIN INSERT INTO t(a) VALUES (2); END",
    );
    assert_eq!(new.len(), 1, "{new:?}");
    assert!(
        new[0].starts_with("an update of `t` (setting `b`)"),
        "{new:?}"
    );
    let (new, not_compared) = asked(OLD_INSERT, "ALTER TABLE t ADD COLUMN b");
    assert!(
        new.is_empty() && not_compared.is_empty(),
        "{new:?} {not_compared:?}"
    );
}

/// A healthy trigger of a column that is not there yet (SQLite allows it) is woken
/// by the plan that adds the column, and routes the new write into the old break.
#[test]
fn a_dormant_trigger_the_new_column_wakes_is_the_plans() {
    let setup = format!(
        "{OLD_INSERT}; CREATE TRIGGER c AFTER UPDATE OF b ON t BEGIN INSERT INTO t(a) VALUES (1); END"
    );
    let (new, _) = asked(&setup, "ALTER TABLE t ADD COLUMN b");
    assert_eq!(new.len(), 1, "{new:?}");
    assert!(
        new[0].starts_with("an update of `t` (setting `b`)"),
        "{new:?}"
    );
    // Negative: the same dormant trigger writing a healthy table wakes nothing.
    let (new, not_compared) = asked(
        "CREATE TABLE t(a); CREATE TABLE h(n); \
         CREATE TRIGGER c AFTER UPDATE OF b ON t BEGIN INSERT INTO h VALUES (1); END",
        "ALTER TABLE t ADD COLUMN b",
    );
    assert!(
        new.is_empty() && not_compared.is_empty(),
        "{new:?} {not_compared:?}"
    );
}

/// A foreign key with a cascade that the plan adds from a child whose update
/// trigger is broken: the new column's update reaches the child through the key.
#[test]
fn a_cascade_the_plan_adds_into_an_old_broken_trigger_is_the_plans() {
    let setup = "CREATE TABLE p(a UNIQUE); CREATE TABLE c2(y); \
        CREATE TRIGGER old AFTER UPDATE ON c2 BEGIN INSERT INTO gone VALUES (1); END";
    let child = "CREATE TABLE c2(y REFERENCES p(b) ON UPDATE CASCADE)";
    let old = "CREATE TRIGGER old AFTER UPDATE ON c2 BEGIN INSERT INTO gone VALUES (1); END";
    let (new, _) = asked(
        setup,
        &format!(
            "DROP TABLE c2; {child}; {old}; ALTER TABLE p ADD COLUMN b; CREATE UNIQUE INDEX pb ON p(b)"
        ),
    );
    assert_eq!(new.len(), 1, "{new:?}");
    assert!(
        new[0].starts_with("an update of `p` (setting `b`)"),
        "{new:?}"
    );
    // Negative: with no cascade the child is not reached.
    let (new, not_compared) = asked(
        setup,
        &format!(
            "DROP TABLE c2; CREATE TABLE c2(y); {old}; ALTER TABLE p ADD COLUMN b; \
             CREATE UNIQUE INDEX pb ON p(b)"
        ),
    );
    assert!(
        new.is_empty() && not_compared.is_empty(),
        "{new:?} {not_compared:?}"
    );
}

/// **Stated limits (DEC-3347.1): where the kind already failed on some name, a new
/// name's failure is a note, whatever new trigger routes into the old break.** The
/// write failed before and fails through one more path, which is not told again,
/// as for an existing name; master said nothing here either.
#[test]
fn a_new_name_beside_a_kind_that_already_failed_is_a_note_and_a_stated_limit() {
    let noted = |setup: &str, change: &str| {
        let (new, not_compared) = asked(setup, change);
        assert!(new.is_empty(), "{new:?}");
        assert_eq!(not_compared.len(), 1, "{not_compared:?}");
    };
    // S13: an old break on `UPDATE OF a`, and a new trigger of `b` that updates `a`.
    noted(
        "CREATE TABLE t(a); \
         CREATE TRIGGER old AFTER UPDATE OF a ON t BEGIN INSERT INTO gone VALUES (1); END",
        "ALTER TABLE t ADD COLUMN b; \
         CREATE TRIGGER n AFTER UPDATE OF b ON t BEGIN UPDATE t SET a = a; END",
    );
    // S9: a second old break that fails every update anyway.
    noted(
        &format!(
            "{OLD_INSERT}; CREATE TRIGGER old2 AFTER UPDATE ON t BEGIN INSERT INTO gone2 VALUES (1); END"
        ),
        "ALTER TABLE t ADD COLUMN b; \
         CREATE TRIGGER n AFTER UPDATE OF b ON t BEGIN INSERT INTO t(a) VALUES (1); END",
    );
    // S8b: a trigger of a chain that already broke the updates, rewritten.
    noted(
        &format!(
            "{OLD_INSERT}; CREATE TRIGGER c AFTER UPDATE ON t BEGIN INSERT INTO t(a) VALUES (1); END"
        ),
        "ALTER TABLE t ADD COLUMN b; DROP TRIGGER c; \
         CREATE TRIGGER c AFTER UPDATE ON t BEGIN INSERT INTO t(a) VALUES (2); END",
    );
    // The kind is the unit: the same old break on the insert leaves the update
    // worked, so there the new name is the plan's (the first test above).
}

/// What "worked before" is, for a view whose writes are refused as a view (a state,
/// not a failure): the kind did not fail, so a new name that fails is the plan's.
/// A table that could not be asked before stays a note: nothing is known of it.
#[test]
fn a_kind_refused_as_a_view_worked_and_a_table_that_could_not_be_asked_did_not() {
    let view = "CREATE TABLE t(a); CREATE VIEW v AS SELECT a FROM t; \
        CREATE TRIGGER old INSTEAD OF INSERT ON v BEGIN INSERT INTO gone VALUES (1); END";
    let remade = "ALTER TABLE t ADD COLUMN b; DROP VIEW v; CREATE VIEW v AS SELECT a, b FROM t; \
        CREATE TRIGGER old INSTEAD OF INSERT ON v BEGIN INSERT INTO gone VALUES (1); END; \
        CREATE TRIGGER n INSTEAD OF UPDATE OF b ON v BEGIN INSERT INTO v(a) VALUES (1); END";
    let (new, _) = asked(view, remade);
    assert_eq!(new.len(), 1, "{new:?}");
    assert!(
        new[0].starts_with("an update of `v` (setting `b`)"),
        "{new:?}"
    );
    // Could not be asked before (the view does not resolve): a note, as before.
    let mut db = file(
        "CREATE TABLE t(a); CREATE VIEW v AS SELECT a FROM t; \
         CREATE TRIGGER g INSTEAD OF UPDATE ON v BEGIN INSERT INTO gone VALUES (1); END",
    );
    db.connection()
        .execute_batch(
            "PRAGMA writable_schema = ON; \
             UPDATE sqlite_schema SET sql = 'CREATE VIEW v AS SELECT a FROM nowhere' \
             WHERE name = 'v'; PRAGMA writable_schema = RESET",
        )
        .expect("a view over a table that is not there");
    let c = db.connection();
    let before = resolution(c).expect("before");
    c.execute_batch(
        "CREATE TABLE nowhere(a, b); DROP VIEW v; CREATE VIEW v AS SELECT a, b FROM nowhere; \
         CREATE TRIGGER g INSTEAD OF UPDATE ON v BEGIN INSERT INTO gone VALUES (1); END",
    )
    .expect("mended");
    let after = resolution(c).expect("after");
    let renamed = Renamed::default();
    assert!(after.new_since(&before, &renamed).is_empty());
    assert!(!after.not_compared(&before, &renamed).is_empty());
}

/// The kind asked under a renamed table: the answer of `t` is the answer of `t2`.
#[test]
fn the_kind_of_a_table_the_plan_renames_is_read_under_its_new_name() {
    let renamed = Renamed {
        tables: vec![("t".into(), "t2".into())],
        columns: Vec::new(),
    };
    let to = "ALTER TABLE t RENAME TO t2; ALTER TABLE t2 ADD COLUMN b; ";
    // Worked under `t` (only its insert failed): the new name of `t2` is the plan's.
    let (new, _) = asked_renamed(
        OLD_INSERT,
        &format!(
            "DROP TRIGGER old; {to}\
             CREATE TRIGGER old AFTER INSERT ON t2 BEGIN INSERT INTO gone VALUES (1); END; \
             CREATE TRIGGER n AFTER UPDATE OF b ON t2 BEGIN INSERT INTO t2(a) VALUES (1); END"
        ),
        &renamed,
    );
    assert_eq!(new.len(), 1, "{new:?}");
    assert!(
        new[0].starts_with("an update of `t2` (setting `b`)"),
        "{new:?}"
    );
    // Failed under `t`: a note under `t2`.
    let (new, not_compared) = asked_renamed(
        BROKEN_NO_LIST,
        &format!(
            "DROP TRIGGER old; {to}\
             CREATE TRIGGER old AFTER UPDATE ON t2 BEGIN INSERT INTO gone VALUES (1); END"
        ),
        &renamed,
    );
    assert!(
        new.is_empty() && not_compared.len() == 1,
        "{new:?} {not_compared:?}"
    );
    // Negative: with no rename given, `t2` is a table the plan makes: all the plan's.
    let (new, _) = asked_renamed(
        BROKEN_NO_LIST,
        &format!(
            "DROP TRIGGER old; {to}\
             CREATE TRIGGER old AFTER UPDATE ON t2 BEGIN INSERT INTO gone VALUES (1); END"
        ),
        &Renamed::default(),
    );
    assert!(!new.is_empty(), "{new:?}");
}

/// A connection that may not write asks no trigger alone, and R needs none: the
/// same plan is refused there too (it was a note: master refused it).
#[test]
fn on_a_connection_that_may_not_write_a_new_column_routed_into_an_old_break_is_refused() {
    let change = "ALTER TABLE t ADD COLUMN b; \
        CREATE TRIGGER n AFTER UPDATE OF b ON t BEGIN INSERT INTO t(a) VALUES (1); END";
    let new = asked_read_only(OLD_INSERT, change);
    assert_eq!(new.len(), 1, "{new:?}");
    assert!(
        new[0].starts_with("an update of `t` (setting `b`)"),
        "{new:?}"
    );
    assert!(asked_read_only(BROKEN_NO_LIST, "ALTER TABLE t ADD COLUMN b").is_empty());
}

// ---- #3379: one answer for a write (DEC-3379.1) ----

/// The decision record, read when the test runs. It is not compiled in: a doc a
/// test includes would make every edit of the record a change to a test binary,
/// which the gate's scope rule does not allow for `docs/decisions/`.
fn record() -> String {
    let path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/decisions/modules.md");
    std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

/// Every answer a write can make, in the order of the table's columns. A new
/// variant of `Written` is a compile error in `written_label`; adding it here too
/// is what makes the table cover it.
fn all_written() -> [Written; 6] {
    [
        Written::Failed("the engine's words".to_owned()),
        Written::Compiled,
        Written::RefusedAsView,
        Written::RefusedUnattributed,
        Written::RefusedUnwritable,
        Written::RelationUnreadable,
    ]
}

fn written_label(written: &Written) -> &'static str {
    match written {
        Written::Compiled => "Compiled",
        Written::Failed(_) => "Failed",
        Written::RefusedAsView => "RefusedAsView",
        Written::RefusedUnattributed => "RefusedUnattributed",
        Written::RefusedUnwritable => "RefusedUnwritable",
        Written::RelationUnreadable => "RelationUnreadable",
    }
}

/// The rows of the table: every answer before. Each row is named by an
/// exhaustive match, so a new variant of `Before` does not compile until it is.
fn row_label(before: &Before) -> &'static str {
    match before {
        Before::Was(Written::Compiled) => "Was(Compiled)",
        Before::Was(Written::Failed(_)) => "Was(Failed)",
        Before::Was(Written::RefusedAsView) => "Was(RefusedAsView)",
        Before::Was(Written::RefusedUnattributed) => "Was(RefusedUnattributed)",
        Before::Was(Written::RefusedUnwritable) => "Was(RefusedUnwritable)",
        Before::Was(Written::RelationUnreadable) => "Was(RelationUnreadable)",
        Before::Served(Still::There(_)) => "Served(There)",
        Before::Served(Still::Gone) => "Served(Gone)",
        Before::Served(Still::Unknown) => "Served(Unknown)",
        Before::NameNotAsked(KindWas::AllWorked) => "NameNotAsked(AllWorked)",
        Before::NameNotAsked(KindWas::SomeFailed) => "NameNotAsked(SomeFailed)",
        Before::NoSuchRelation => "NoSuchRelation",
    }
}

fn all_before() -> Vec<Before> {
    let was = all_written().into_iter().map(Before::Was);
    let served = [
        Still::There(vec!["g".to_owned()]),
        Still::Gone,
        Still::Unknown,
    ]
    .map(Before::Served);
    let names = [KindWas::AllWorked, KindWas::SomeFailed].map(Before::NameNotAsked);
    was.chain(served)
        .chain(names)
        .chain([Before::NoSuchRelation])
        .collect()
}

fn letter(told: Told) -> &'static str {
    match told {
        Told::Old => "O",
        Told::ThePlans => "P",
        Told::NotCompared => "N",
        Told::NoLongerServed => "L",
        Told::Silent => "S",
    }
}

/// Where the table after `marker` in the decision record differs from what the
/// code computes: `computed` is each row's label and its cells, one per column of
/// `columns`. Nothing here repeats a `match`: the table is the record's, the rows
/// and columns are named by exhaustive matches in the callers.
fn grid_differs(
    record: &str,
    marker: &str,
    columns: &[&str],
    computed: &[(&str, Vec<&str>)],
) -> Vec<String> {
    assert_eq!(record.matches(marker).count(), 1, "one marker");
    let after = record.split(marker).nth(1).expect("a marker");
    let block = after.split("```text\n").nth(1).expect("a block");
    let block = block.split("```").next().expect("its end");
    let mut lines = block.lines().filter(|line| !line.trim().is_empty());
    let header: Vec<&str> = lines.next().expect("a header").split_whitespace().collect();
    let mut found = Vec::new();
    if header[1..] != *columns {
        found.push(format!("columns {:?} are not {columns:?}", &header[1..]));
    }
    let rows: Vec<Vec<&str>> = lines
        .map(|line| line.split_whitespace().collect())
        .collect();
    let labels: Vec<&str> = computed.iter().map(|(label, _)| *label).collect();
    let read: Vec<&str> = rows.iter().map(|row| row[0]).collect();
    if read != labels {
        found.push(format!("rows {read:?} are not {labels:?}"));
        return found;
    }
    for ((label, cells), row) in computed.iter().zip(&rows) {
        // A row's width first: `zip` stops at the shorter side, so a row that is
        // cut short, or has a cell too many, would be read as the cells it has
        // and pass (#3458).
        if row.len() != columns.len() + 1 {
            found.push(format!(
                "{label}: the record has {} cells, not {}",
                row.len() - 1,
                columns.len()
            ));
            continue;
        }
        for ((column, told), cell) in columns.iter().zip(cells).zip(&row[1..]) {
            if told != cell {
                found.push(format!(
                    "{label} x {column}: the record says {cell}, the code {told}"
                ));
            }
        }
    }
    found
}

/// Where the table of DEC-3379.1 differs from `verdict`, one line each.
fn grid_disagreements(record: &str) -> Vec<String> {
    let after = all_written();
    let columns: Vec<&str> = after.iter().map(written_label).collect();
    let computed: Vec<(&str, Vec<&str>)> = all_before()
        .iter()
        .map(|was| {
            let cells = after.iter().map(|now| letter(verdict(was, now)));
            (row_label(was), cells.collect())
        })
        .collect();
    grid_differs(record, "<!-- verdict-grid -->", &columns, &computed)
}

#[test]
fn the_verdict_is_the_table_of_the_decision_record() {
    let wrong = grid_disagreements(&record());
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn a_table_that_differs_from_the_verdict_is_found() {
    // Negative: one cell changed, a row dropped and a column renamed are each
    // found, so the product test cannot pass on a table that has drifted.
    let record = record();
    let edit = |start: &str, from: &str, to: &str| {
        let line = record
            .lines()
            .find(|line| line.starts_with(start))
            .expect(start);
        record.replacen(line, &line.replacen(from, to, 1), 1)
    };
    let cell = grid_disagreements(&edit("Was(Failed)", "O", "P"));
    assert_eq!(cell.len(), 1, "{cell:?}");
    // The one cell that is a note: made a silence, it is found.
    let note = grid_disagreements(&edit("Served(There)", "L", "S"));
    assert_eq!(note.len(), 1, "{note:?}");
    assert!(
        note[0].contains("Served(There) x RefusedAsView"),
        "{note:?}"
    );
    assert!(
        !grid_disagreements(&edit("NoSuchRelation", "NoSuchRelation", "NoSuchRelationX"))
            .is_empty()
    );
    assert!(!grid_disagreements(&edit("before/after", "Failed", "Broken")).is_empty());
    // A row cut short, and one with a cell too many, are each found: the cells
    // that remain are all right, so only the row's width says so.
    let short = grid_disagreements(&edit(
        "Was(Failed)",
        "O      S        S             S                   S                 S",
        "O",
    ));
    assert_eq!(short.len(), 1, "{short:?}");
    assert!(
        short[0].starts_with("Was(Failed): the record has 1 cells"),
        "{short:?}"
    );
    let long = grid_disagreements(&edit("Was(Failed)", "O", "O S"));
    assert_eq!(long.len(), 1, "{long:?}");
    assert!(
        long[0].starts_with("Was(Failed): the record has 7 cells"),
        "{long:?}"
    );
}

/// The answer a database gives for one write, as it was before a plan.
fn state(
    setup: &str,
    unread: &[&str],
    table: &str,
    kind: &'static str,
    name: Option<&str>,
) -> Before {
    let mut db = file(setup);
    unread_heads(&mut db, unread);
    answer_of(
        &resolution(db.connection()).expect("asked"),
        table,
        kind,
        name,
    )
}

/// Leaves the heads of the triggers `names` unread, by the one text the engine
/// loads in the main catalog and the head does not read: `CREATE TEMP TRIGGER`
/// (DEC-3427.1; `IF NOT EXISTS` is read).
fn unread_heads(db: &mut Fresh, names: &[&str]) {
    edit_heads(db, names, UNREAD_EDIT);
}

/// Writes `edit` in place of `CREATE TRIGGER` in the stored text of each of
/// `names`, as an edit of the catalog by hand does, and opens the file again.
fn edit_heads(db: &mut Fresh, names: &[&str], edit: &str) {
    for name in names {
        db.connection()
            .execute_batch(&format!(
                "PRAGMA writable_schema = ON; \
                 UPDATE sqlite_schema SET sql = replace(sql, 'CREATE TRIGGER {name}', \
                 '{mark} {name}') WHERE name = '{name}'; \
                 PRAGMA writable_schema = RESET",
                mark = edit
            ))
            .expect("rewritten");
    }
    if !names.is_empty() {
        db.reopen();
    }
}

const BROKEN_BODY: &str = "BEGIN INSERT INTO gone VALUES (1); END";

fn failed_words(before: &Before) -> Option<&str> {
    match before {
        Before::Was(Written::Failed(words)) => Some(words),
        Before::Was(
            Written::Compiled
            | Written::RefusedAsView
            | Written::RefusedUnattributed
            | Written::RefusedUnwritable
            | Written::RelationUnreadable,
        )
        | Before::Served(_)
        | Before::NameNotAsked(_)
        | Before::NoSuchRelation => None,
    }
}

#[test]
fn a_write_that_compiled_is_answered_compiled() {
    let setup = "CREATE TABLE t(a)";
    for (kind, name) in [
        ("insert", None),
        ("delete", None),
        ("update", Some("a")),
        ("update", Some("ROWID")),
    ] {
        assert_eq!(
            state(setup, &[], "t", kind, name),
            Before::Was(Written::Compiled),
            "{kind} {name:?}"
        );
    }
    // Negative: what was never asked is not "compiled".
    assert_eq!(
        state(setup, &[], "t", "update", Some("zz")),
        Before::NameNotAsked(KindWas::AllWorked)
    );
    assert_eq!(
        state(setup, &[], "u", "insert", None),
        Before::NoSuchRelation
    );
}

#[test]
fn a_write_that_failed_is_answered_with_the_engines_words() {
    let setup = format!("CREATE TABLE t(a); CREATE TRIGGER g AFTER UPDATE ON t {BROKEN_BODY}");
    let was = state(&setup, &[], "t", "update", Some("a"));
    assert!(
        failed_words(&was).is_some_and(|words| words.contains("main.gone")),
        "{was:?}"
    );
    // Negative: the kinds that do not fire it compiled.
    assert_eq!(
        state(&setup, &[], "t", "insert", None),
        Before::Was(Written::Compiled)
    );
}

#[test]
fn a_view_write_no_trigger_serves_is_answered_refused_as_a_view() {
    let setup = "CREATE TABLE t(a); CREATE VIEW v AS SELECT a FROM t; \
                 CREATE TRIGGER g INSTEAD OF DELETE ON v BEGIN DELETE FROM t; END";
    assert_eq!(
        state(setup, &[], "v", "insert", None),
        Before::Was(Written::RefusedAsView)
    );
    assert_eq!(
        state(setup, &[], "v", "update", Some("a")),
        Before::Was(Written::RefusedAsView)
    );
    // Negative: the write a trigger serves is not refused, and a view's compiled
    // write says which trigger served it.
    assert_eq!(
        state(setup, &[], "v", "delete", None),
        Before::Served(Still::There(vec!["g".to_owned()]))
    );
}

/// The two measurements DEC-3379.1 gives for an unread head: a write that no
/// trigger serves is still refused with the view's words, which with a head unread
/// is not known to be the view's own, and a trigger that serves a write does not
/// refuse it, read or not.
#[test]
fn an_unread_head_leaves_the_refusal_unattributed_and_the_serving_trigger_failing() {
    let beside = "CREATE TABLE t(a); CREATE VIEW v AS SELECT a FROM t; \
                  CREATE TRIGGER dg INSTEAD OF UPDATE OF b ON v BEGIN DELETE FROM t; END";
    assert_eq!(
        state(beside, &["dg"], "v", "update", Some("a")),
        Before::Was(Written::RefusedUnattributed)
    );
    // Negative: the same view with the head read refuses it as the view's own.
    assert_eq!(
        state(beside, &[], "v", "update", Some("a")),
        Before::Was(Written::RefusedAsView)
    );
    // Negative: an unread trigger with no list serves every update, and its
    // broken body shows as a failure of the update of every name.
    let serving = format!(
        "CREATE TABLE t(a); CREATE VIEW v AS SELECT a FROM t; \
         CREATE TRIGGER dg INSTEAD OF UPDATE ON v {BROKEN_BODY}"
    );
    let was = state(&serving, &["dg"], "v", "update", Some("a"));
    assert!(failed_words(&was).is_some(), "{was:?}");
}

#[test]
fn a_write_to_an_unwritable_module_is_answered_refused_as_unwritable() {
    let setup = "CREATE VIRTUAL TABLE ft USING fts5(body); CREATE VIRTUAL TABLE x USING fts5vocab(ft, 'row')";
    assert_eq!(
        state(setup, &[], "x", "insert", None),
        Before::Was(Written::RefusedUnwritable)
    );
    // Negative: the table the module is over takes its writes.
    assert_eq!(
        state(setup, &[], "ft", "insert", None),
        Before::Was(Written::Compiled)
    );
}

#[test]
fn the_writes_of_a_relation_that_cannot_be_read_are_answered_unreadable() {
    let setup = "CREATE TABLE t(a); CREATE VIEW v AS SELECT * FROM missing";
    for (kind, name) in [("insert", None), ("update", Some("anything"))] {
        assert_eq!(
            state(setup, &[], "v", kind, name),
            Before::Was(Written::RelationUnreadable)
        );
    }
    // Negative: its neighbour is read.
    assert_eq!(
        state(setup, &[], "t", "insert", None),
        Before::Was(Written::Compiled)
    );
}

#[test]
fn a_name_that_was_not_asked_carries_what_its_kind_did() {
    let worked = "CREATE TABLE t(a); CREATE TRIGGER g AFTER INSERT ON t BEGIN INSERT INTO gone VALUES (1); END";
    assert_eq!(
        state(worked, &[], "t", "update", Some("b")),
        Before::NameNotAsked(KindWas::AllWorked)
    );
    let failed = format!("CREATE TABLE t(a); CREATE TRIGGER g AFTER UPDATE ON t {BROKEN_BODY}");
    assert_eq!(
        state(&failed, &[], "t", "update", Some("b")),
        Before::NameNotAsked(KindWas::SomeFailed)
    );
    // Negative: another kind's failure is not this kind's.
    assert_eq!(
        state(&failed, &[], "t", "insert", None),
        Before::Was(Written::Compiled)
    );
}

/// A generated column cannot be set, so it was not asked, and a plan that makes it
/// ordinary adds a name like any other (the maintainer's decision, DEC-3379.1).
#[test]
fn a_generated_column_was_not_asked_and_reads_as_a_new_name() {
    let setup = "CREATE TABLE t(a, g AS (a + 1))";
    assert_eq!(
        state(setup, &[], "t", "update", Some("g")),
        Before::NameNotAsked(KindWas::AllWorked)
    );
    // Negative: the column beside it was asked.
    assert_eq!(
        state(setup, &[], "t", "update", Some("a")),
        Before::Was(Written::Compiled)
    );
}

#[test]
fn a_relation_the_plan_renames_is_looked_up_under_its_old_name_and_one_it_takes_over_is_new() {
    let mut db = file("CREATE TABLE t(a, b)");
    let before = resolution(db.connection()).expect("asked");
    let renamed = Renamed {
        tables: vec![("t".into(), "u".into())],
        columns: vec![("u".into(), "a".into(), "c".into())],
    };
    let backward = Backward::of(&renamed);
    let was = |table, name| {
        before
            .relations
            .answer(&backward, table, &[], "update", Some(name))
    };
    assert_eq!(was("u", "c"), Before::Was(Written::Compiled), "u.c was t.a");
    assert_eq!(was("u", "b"), Before::Was(Written::Compiled));
    // The name `t` was renamed away: a table of that name now is the plan's, and
    // so is a column `a` of `u`, which was renamed away to `c`.
    assert_eq!(was("t", "a"), Before::NoSuchRelation, "{renamed:?}");
    assert_eq!(was("u", "a"), Before::NameNotAsked(KindWas::AllWorked));
    // Names are compared without ASCII case, as SQLite does, in all three rules.
    assert_eq!(was("U", "C"), Before::Was(Written::Compiled));
    assert_eq!(was("T", "A"), Before::NoSuchRelation);
    assert_eq!(was("U", "A"), Before::NameNotAsked(KindWas::AllWorked));
    // Where two renames end in one name the first is the one it was before, as
    // the linear search this index replaced said.
    let twice = Renamed {
        tables: vec![("t".into(), "u".into()), ("w".into(), "U".into())],
        columns: Vec::new(),
    };
    let twice = Backward::of(&twice);
    let first = before.relations.answer(&twice, "u", &[], "insert", None);
    assert_eq!(
        first,
        Before::Was(Written::Compiled),
        "u was t, which was asked"
    );
    // Negative: without the plan's renames the names are themselves.
    let none = Backward::of(&Renamed::default());
    assert_eq!(
        before
            .relations
            .answer(&none, "t", &[], "update", Some("a")),
        Before::Was(Written::Compiled)
    );
    assert_eq!(
        before
            .relations
            .answer(&none, "u", &[], "update", Some("a")),
        Before::NoSuchRelation
    );
}

/// A database as it was before a plan and as it is after it, asked on a connection
/// that may write or one that may not (the rebuild's transaction).
fn before_and_after(
    setup: &str,
    unread: &[&str],
    plan: &str,
    read_only: bool,
) -> (Resolution, Resolution) {
    edited_before_and_after(setup, UNREAD_EDIT, unread, plan, read_only)
}

/// [`before_and_after`] of a database whose triggers `names` were edited by hand
/// to begin with `edit` (what is written in place of `CREATE TRIGGER`).
fn edited_before_and_after(
    setup: &str,
    edit: &str,
    names: &[&str],
    plan: &str,
    read_only: bool,
) -> (Resolution, Resolution) {
    let mut db = file(setup);
    edit_heads(&mut db, names, edit);
    let c = db.connection();
    let set = |only: bool| {
        let pragma = if only { "ON" } else { "OFF" };
        c.execute_batch(&format!("PRAGMA query_only = {pragma}"))
            .expect("pragma");
    };
    set(read_only);
    let before = resolution(c).expect("before");
    set(false);
    c.execute_batch(plan)
        .unwrap_or_else(|e| panic!("{plan}: {e}"));
    set(read_only);
    let after = resolution(c).expect("after");
    (before, after)
}

/// What `plan` tells of a plan, on a connection that may write or one that may not
/// (the rebuild's transaction), as the notes and the refusals.
fn told(
    setup: &str,
    unread: &[&str],
    plan: &str,
    renamed: &Renamed,
    read_only: bool,
) -> (Vec<String>, Vec<String>) {
    edited_told(setup, UNREAD_EDIT, unread, plan, renamed, read_only)
}

fn edited_told(
    setup: &str,
    edit: &str,
    names: &[&str],
    plan: &str,
    renamed: &Renamed,
    read_only: bool,
) -> (Vec<String>, Vec<String>) {
    let (before, after) = edited_before_and_after(setup, edit, names, plan, read_only);
    (
        after.new_since(&before, renamed),
        after.not_compared(&before, renamed),
    )
}

/// The lines a plan says of the writes a view stops taking (#3405).
fn unserved(setup: &str, unread: &[&str], plan: &str, read_only: bool) -> Vec<String> {
    let (before, after) = before_and_after(setup, unread, plan, read_only);
    after.unserved(&before, &Renamed::default())
}

const UNREAD_VIEW: &str = "CREATE TABLE t(a); CREATE VIEW v AS SELECT * FROM t; \
    CREATE TRIGGER dg INSTEAD OF DELETE ON v BEGIN DELETE FROM t; END";

/// The decided cell (M1, amended 2026-12-10): a write the engine refused with the
/// view's words before the plan, on a view with a trigger the reader cannot parse,
/// and that fails after it, is **a note**, as it was before #3379: nothing shows
/// the refusal was the view's own. Where a trigger can be asked alone, the
/// trigger's line stands for the write's.
#[test]
fn a_view_write_refused_beside_an_unread_head_is_a_note_when_it_fails_after() {
    let plan = format!("CREATE TRIGGER g INSTEAD OF UPDATE ON v {BROKEN_BODY}");
    let none = Renamed::default();
    let (new, notes) = told(UNREAD_VIEW, &["dg"], &plan, &none, true);
    assert!(new.is_empty(), "{new:?}");
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert!(
        notes[0].starts_with("an update of `v` (setting `a`")
            && notes[0].ends_with("does not compile: no such table: main.gone"),
        "{notes:?}"
    );
    let (new, notes) = told(UNREAD_VIEW, &["dg"], &plan, &none, false);
    assert!(notes.is_empty(), "{notes:?}");
    assert_eq!(new.len(), 1, "{new:?}");
    assert!(
        new[0].starts_with("the trigger `g` on `v` does not compile after the plan"),
        "{new:?}"
    );
    // Negative: a healthy trigger breaks nothing, on either connection.
    for only in [true, false] {
        let healthy = "CREATE TRIGGER g INSTEAD OF UPDATE ON v BEGIN DELETE FROM t; END";
        assert_eq!(
            told(UNREAD_VIEW, &["dg"], healthy, &none, only),
            (vec![], vec![]),
            "{only}"
        );
    }
    // Negative: with every head read the same plan is the plan's, on a connection
    // that cannot isolate a trigger too: M1's refusal stands where it is known.
    let (new, notes) = told(UNREAD_VIEW, &[], &plan, &none, true);
    assert!(notes.is_empty(), "{notes:?}");
    assert_eq!(new.len(), 1, "{new:?}");
    assert!(
        new[0].contains("after the plan, though it did not fail before it"),
        "{new:?}"
    );
}

/// The view of the review of `f43175358`: an unread trigger serves the update, and
/// its body writes its own view in a way no trigger serves, so the engine says the
/// view's words of the body (measured on 3.46.1). A plan that adds the insert
/// trigger the body needs turns that into `no such table`, which was broken before
/// the plan: a note, and never the plan's, on a connection that may write and on
/// one that may not.
#[test]
fn a_break_that_an_unread_trigger_hid_behind_the_views_words_is_not_the_plans() {
    let setup = "CREATE TABLE t(a, b); CREATE VIEW v AS SELECT a, b FROM t; \
                 CREATE TRIGGER u INSTEAD OF UPDATE ON v BEGIN \
                 INSERT INTO v VALUES (1, 2); UPDATE gone2 SET x = 1; END";
    let plan = "CREATE TRIGGER i INSTEAD OF INSERT ON v \
                BEGIN INSERT INTO t VALUES (new.a, new.b); END";
    let none = Renamed::default();
    for only in [false, true] {
        let (new, notes) = told(setup, &["u"], plan, &none, only);
        assert!(new.is_empty(), "{only}: {new:?}");
        assert_eq!(notes.len(), 1, "{only}: {notes:?}");
        assert!(
            notes[0].starts_with("an update of `v` (setting `a`, `b`")
                && notes[0].ends_with("does not compile: no such table: main.gone2"),
            "{only}: {notes:?}"
        );
        // Negative: with the head read the trigger fires, the write failed before
        // the plan, and it still does: nothing is told, and nothing is the plan's.
        assert_eq!(
            told(setup, &[], plan, &none, only),
            (vec![], vec![]),
            "{only}"
        );
        // Negative: a plan that changes nothing of the view says nothing.
        let same = told(setup, &["u"], "CREATE TABLE z(x)", &none, only);
        assert_eq!(same, (vec![], vec![]), "{only}");
    }
}

/// **A stated limit (DEC-3379.1, N12; the design of #3427), pinned as it is.** A new
/// name beside a kind whose answers were unattributed refusals is charged to the
/// plan, as on `origin/master`: the reviewer's case, where an unread trigger that
/// serves every update has a body that writes a missing table, and a plan adds a
/// column and the insert trigger the body needs. The update of `a` is a note, and
/// the update of `c` refuses the plan, though the break is the trigger's own and
/// was there before it. The same rule is right where the plan's own trigger is
/// the route into an old break (the round 10 case); the table cannot tell the two
/// apart, so a change that made this note would turn that refusal into one too.
#[test]
fn a_new_name_beside_an_unread_head_refusal_is_charged_to_the_plan_even_for_an_old_break() {
    let setup = "CREATE TABLE t(a); CREATE VIEW v AS SELECT * FROM t; \
                 CREATE TRIGGER u INSTEAD OF UPDATE ON v BEGIN \
                 INSERT INTO v(a) VALUES (1); UPDATE gone2 SET x = 1; END";
    let plan = "ALTER TABLE t ADD COLUMN c; CREATE TRIGGER i INSTEAD OF INSERT ON v \
                BEGIN INSERT INTO t(a) VALUES (new.a); END";
    let none = Renamed::default();
    for only in [false, true] {
        let (new, notes) = told(setup, &["u"], plan, &none, only);
        assert_eq!(notes.len(), 1, "{only}: {notes:?}");
        assert!(
            notes[0].starts_with("an update of `v` (setting `a`")
                && notes[0].ends_with("does not compile: no such table: main.gone2"),
            "{only}: {notes:?}"
        );
        assert_eq!(new.len(), 1, "{only}: {new:?}");
        assert!(
            new[0].starts_with("an update of `v` (setting `c`)")
                && new[0].contains("after the plan, though it did not fail before it")
                && new[0].ends_with("no such table: main.gone2"),
            "{only}: {new:?}"
        );
        // Negative: with the head read the write failed before the plan, so the new
        // name is a note and nothing refuses the plan.
        let (new, notes) = told(setup, &[], plan, &none, only);
        assert!(new.is_empty(), "{only}: {new:?}");
        assert_eq!(notes.len(), 1, "{only}: {notes:?}");
        assert!(
            notes[0].starts_with("an update of `v` (setting `c`)")
                && !notes[0].contains("after the plan"),
            "{only}: {notes:?}"
        );
    }
}

/// An unread head that is healthy, beside a write nothing serves: the refusal is
/// the view's own in fact, and a plan that changes nothing of the view, or adds a
/// healthy trigger, says nothing.
#[test]
fn a_healthy_unread_head_beside_a_refused_write_says_nothing() {
    let none = Renamed::default();
    for only in [false, true] {
        for plan in [
            "CREATE TABLE z(x)",
            "CREATE TRIGGER g INSTEAD OF UPDATE ON v BEGIN DELETE FROM t; END",
        ] {
            assert_eq!(
                told(UNREAD_VIEW, &["dg"], plan, &none, only),
                (vec![], vec![]),
                "{only}: {plan}"
            );
        }
    }
}

/// A plan that drops the unread trigger declares it: nothing is told, whether its
/// body was healthy or broke the view's words.
#[test]
fn a_dropped_unread_trigger_is_declared_and_says_nothing() {
    let none = Renamed::default();
    let broken = "CREATE TABLE t(a, b); CREATE VIEW v AS SELECT a, b FROM t; \
                  CREATE TRIGGER u INSTEAD OF UPDATE ON v BEGIN \
                  INSERT INTO v VALUES (1, 2); UPDATE gone2 SET x = 1; END";
    for only in [false, true] {
        assert_eq!(
            told(UNREAD_VIEW, &["dg"], "DROP TRIGGER dg", &none, only),
            (vec![], vec![]),
            "{only}"
        );
        assert_eq!(
            told(broken, &["u"], "DROP TRIGGER u", &none, only),
            (vec![], vec![]),
            "{only}"
        );
    }
}

/// A view with one trigger read and one not: a write the read trigger serves is
/// answered as before, a write nothing read serves is unattributed, and a plan
/// that cuts the read trigger is not told (a note names a refusal it can stand
/// behind, and here an unread head may be what refuses). With every head read the
/// same plan is told, which is #3405's note.
#[test]
fn a_view_with_one_head_read_and_one_not_attributes_only_what_the_read_one_serves() {
    let base = "CREATE TABLE t(a, b); CREATE VIEW v AS SELECT a, b FROM t; ";
    let r = "CREATE TRIGGER r INSTEAD OF UPDATE OF a ON v BEGIN UPDATE t SET a = new.a; END; ";
    let dg = "CREATE TRIGGER dg INSTEAD OF DELETE ON v BEGIN DELETE FROM t; END";
    let setup = format!("{base}{r}{dg}");
    assert_eq!(
        state(&setup, &["dg"], "v", "update", Some("a")),
        Before::Served(Still::There(vec!["r".to_owned()]))
    );
    assert_eq!(
        state(&setup, &["dg"], "v", "update", Some("b")),
        Before::Was(Written::RefusedUnattributed)
    );
    let none = Renamed::default();
    let broken = format!("CREATE TRIGGER g INSTEAD OF UPDATE OF b ON v {BROKEN_BODY}");
    let (new, notes) = told(&setup, &["dg"], &broken, &none, true);
    assert!(new.is_empty(), "{new:?}");
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert!(
        notes[0].starts_with("an update of `v` (setting `b`)"),
        "{notes:?}"
    );
    let cut = "DROP TRIGGER r; CREATE TRIGGER r INSTEAD OF UPDATE OF b ON v \
               BEGIN UPDATE t SET b = new.b; END";
    for only in [false, true] {
        assert_eq!(
            unserved(&setup, &["dg"], cut, only),
            Vec::<String>::new(),
            "{only}"
        );
        // Negative: the head read, the same cut is told.
        assert_eq!(unserved(&setup, &[], cut, only).len(), 1, "{only}");
    }
}

/// Every head read keeps M1's collapse: the refusal is the view's own, whether or
/// not a trigger is on the view, and a plan that breaks the write is told on a
/// connection that cannot isolate a trigger.
#[test]
fn a_view_with_every_head_read_keeps_the_refusal_as_the_views_own() {
    assert_eq!(
        state(UNREAD_VIEW, &[], "v", "update", Some("a")),
        Before::Was(Written::RefusedAsView)
    );
    let bare = "CREATE TABLE t(a); CREATE VIEW v AS SELECT a FROM t";
    assert_eq!(
        state(bare, &[], "v", "insert", None),
        Before::Was(Written::RefusedAsView)
    );
}

/// The round 10 case: an unread trigger head beside a broken insert trigger, and a
/// plan that adds a column and an `INSTEAD OF UPDATE OF` trigger of it that inserts
/// into the view. It is refused, on every connection: the name is the plan's own
/// (`NameNotAsked`), so the answer about the refusal beside the unread head is not
/// asked, and the other names of the kind did not fail.
#[test]
fn the_round_10_case_is_refused_on_every_connection() {
    let setup = "CREATE TABLE t(a); CREATE VIEW v AS SELECT * FROM t; \
                 CREATE TRIGGER dg INSTEAD OF DELETE ON v BEGIN DELETE FROM t; END; \
                 CREATE TRIGGER ig INSTEAD OF INSERT ON v BEGIN INSERT INTO gone VALUES (1); END";
    let plan = "ALTER TABLE t ADD COLUMN b; CREATE TRIGGER n INSTEAD OF UPDATE OF b ON v \
                BEGIN INSERT INTO v(a) VALUES (1); END";
    let none = Renamed::default();
    for only in [true, false] {
        let (new, notes) = told(setup, &["dg"], plan, &none, only);
        assert!(notes.is_empty(), "{only}: {notes:?}");
        assert_eq!(new.len(), 1, "{only}: {new:?}");
        assert!(
            new[0].starts_with("an update of `v` (setting `b`)"),
            "{only}: {new:?}"
        );
    }
    // Negative: the column alone, with no trigger of it, breaks nothing.
    let (new, notes) = told(setup, &["dg"], "ALTER TABLE t ADD COLUMN b", &none, false);
    assert!(new.is_empty() && notes.is_empty(), "{new:?} {notes:?}");
}

/// The decided cell (M2): a table put in place of an unwritable module's table is
/// the plan's own, and what fails on it is the plan's.
#[test]
fn a_table_that_replaces_an_unwritable_module_is_the_plans_own() {
    let setup = "CREATE VIRTUAL TABLE ft USING fts5(body); CREATE VIRTUAL TABLE x USING fts5vocab(ft, 'row')";
    let plan = format!(
        "DROP TABLE x; CREATE TABLE x(term, doc, cnt); CREATE TRIGGER g AFTER INSERT ON x {BROKEN_BODY}"
    );
    let none = Renamed::default();
    let (new, notes) = told(setup, &[], &plan, &none, false);
    assert!(notes.is_empty(), "{notes:?}");
    assert_eq!(new.len(), 1, "{new:?}");
    assert!(
        new[0].starts_with("the trigger `g` on `x` does not compile after the plan"),
        "{new:?}"
    );
    let (new, _) = told(setup, &[], &plan, &none, true);
    assert!(
        new.iter()
            .any(|line| line.starts_with("an insert into `x`")),
        "{new:?}"
    );
    // Negative: a healthy table in its place breaks nothing.
    let healthy = "DROP TABLE x; CREATE TABLE x(term, doc, cnt)";
    assert_eq!(told(setup, &[], healthy, &none, false), (vec![], vec![]));
}

/// The decided cell (M4): a generated column the plan makes ordinary is a new name,
/// a note beside a kind that failed and the plan's beside one that worked.
#[test]
fn a_generated_column_made_ordinary_is_a_new_name() {
    let broken = format!("CREATE TRIGGER old AFTER UPDATE ON t {BROKEN_BODY}");
    let remake = "ALTER TABLE t DROP COLUMN g; ALTER TABLE t ADD COLUMN g";
    let none = Renamed::default();
    let failed = format!("CREATE TABLE t(a, g AS (a + 1)); {broken}");
    let plan = format!("DROP TRIGGER old; {remake}; {broken}");
    let (new, notes) = told(&failed, &[], &plan, &none, false);
    assert!(new.is_empty(), "{new:?}");
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert!(
        notes[0].starts_with("an update of `t` (setting `g`)"),
        "{notes:?}"
    );
    let worked = format!(
        "CREATE TABLE t(a, g AS (a + 1)); CREATE TRIGGER ig AFTER INSERT ON t {BROKEN_BODY}"
    );
    let plan = format!(
        "DROP TRIGGER ig; {remake}; CREATE TRIGGER ig AFTER INSERT ON t {BROKEN_BODY}; \
         CREATE TRIGGER n AFTER UPDATE OF g ON t BEGIN INSERT INTO t(a) VALUES (1); END"
    );
    let (new, notes) = told(&worked, &[], &plan, &none, false);
    assert!(notes.is_empty(), "{notes:?}");
    assert_eq!(new.len(), 1, "{new:?}");
    assert!(
        new[0].starts_with("an update of `t` (setting `g`)"),
        "{new:?}"
    );
}

/// A name the plan renamed away and another thing takes over is new: the old
/// thing's answer is not read for it (the rule of the backward mapping).
#[test]
fn a_name_renamed_away_and_taken_over_is_a_new_thing() {
    let setup = format!("CREATE TABLE t(a); CREATE TRIGGER g AFTER UPDATE ON t {BROKEN_BODY}");
    let rename = format!(
        "DROP TRIGGER g; ALTER TABLE t RENAME TO u; CREATE TRIGGER g AFTER UPDATE ON u {BROKEN_BODY}"
    );
    let renamed = Renamed {
        tables: vec![("t".into(), "u".into())],
        columns: Vec::new(),
    };
    // Negative: the rename alone leaves the old break old.
    assert_eq!(
        told(&setup, &[], &rename, &renamed, false),
        (vec![], vec![])
    );
    // A new table takes the name `t` and breaks: the plan's, not the old `t`'s.
    let taken =
        format!("{rename}; CREATE TABLE t(a); CREATE TRIGGER g2 AFTER UPDATE ON t {BROKEN_BODY}");
    let (new, notes) = told(&setup, &[], &taken, &renamed, false);
    assert!(notes.is_empty(), "{notes:?}");
    assert_eq!(new.len(), 1, "{new:?}");
    assert!(new[0].starts_with("the trigger `g2` on `t`"), "{new:?}");
    // The same for a column: `a` was renamed to `c`, and a new column `a` is a new
    // name beside a kind that failed, which is a note.
    let columns = Renamed {
        tables: Vec::new(),
        columns: vec![("t".into(), "a".into(), "c".into())],
    };
    let renamed_column = format!(
        "DROP TRIGGER g; ALTER TABLE t RENAME COLUMN a TO c; CREATE TRIGGER g AFTER UPDATE ON t {BROKEN_BODY}"
    );
    assert_eq!(
        told(&setup, &[], &renamed_column, &columns, false),
        (vec![], vec![])
    );
    let added = format!(
        "DROP TRIGGER g; ALTER TABLE t RENAME COLUMN a TO c; ALTER TABLE t ADD COLUMN a; CREATE TRIGGER g AFTER UPDATE ON t {BROKEN_BODY}"
    );
    let (new, notes) = told(&setup, &[], &added, &columns, false);
    assert!(new.is_empty(), "{new:?}");
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert!(
        notes[0].starts_with("an update of `t` (setting `a`)"),
        "{notes:?}"
    );
}

/// The cells that say nothing (M5 among them): a write that does not fail after the
/// plan is silent, whatever it was before. A plan that drops the only trigger that
/// served a view's update leaves the update refused as the view's own: the drop is
/// what was declared.
#[test]
fn a_write_that_does_not_fail_after_the_plan_says_nothing() {
    let none = Renamed::default();
    let served = "CREATE TABLE t(a); CREATE VIEW v AS SELECT * FROM t; \
                  CREATE TRIGGER g INSTEAD OF UPDATE ON v BEGIN UPDATE t SET a = 1; END";
    assert_eq!(
        told(served, &[], "DROP TRIGGER g", &none, false),
        (vec![], vec![])
    );
    let broken = format!(
        "CREATE TABLE t(a); CREATE VIEW v AS SELECT * FROM t; CREATE TRIGGER g INSTEAD OF UPDATE ON v {BROKEN_BODY}"
    );
    assert_eq!(
        told(&broken, &[], "DROP TRIGGER g", &none, false),
        (vec![], vec![])
    );
    // A view the plan makes unreadable is told by its own line and by no write's.
    let (new, notes) = told(served, &[], "DROP TABLE t", &none, false);
    assert!(notes.is_empty(), "{notes:?}");
    assert_eq!(new.len(), 1, "{new:?}");
    assert!(
        new[0].starts_with("the view `v` cannot be selected from after the plan"),
        "{new:?}"
    );
    // Negative: a write that worked and fails now is told.
    let plan = format!("CREATE TRIGGER h AFTER UPDATE ON t {BROKEN_BODY}");
    assert!(
        !told("CREATE TABLE t(a)", &[], &plan, &none, false)
            .0
            .is_empty()
    );
}

/// The order a line lists its names in is the order they were asked, which is
/// the order of the table's columns and not the sorted one.
#[test]
fn the_lines_keep_the_order_things_were_asked_in() {
    // On a connection that may not write a trigger is not asked alone, so the
    // lines are the writes' own.
    let plan = format!(
        "CREATE TRIGGER gz AFTER UPDATE ON z {BROKEN_BODY}; CREATE TRIGGER gy AFTER UPDATE ON y {BROKEN_BODY}"
    );
    let setup = "CREATE TABLE z(b, a); CREATE TABLE y(d, c)";
    let (lines, _) = told(setup, &[], &plan, &Renamed::default(), true);
    let pos = |needle: &str| {
        lines
            .iter()
            .position(|line| line.contains(needle))
            .expect(needle)
    };
    assert!(
        lines[pos("`z`")].contains("(setting `b`, `a`, `rowid`, `_rowid_`, `oid`)"),
        "{lines:?}"
    );
    assert!(
        lines[pos("`y`")].contains("(setting `d`, `c`, `rowid`, `_rowid_`, `oid`)"),
        "{lines:?}"
    );
    // The relations are told in the order they are visited (by name), and the
    // names of one in the order of its columns (`b` before `a`): a map keyed by
    // the name of a column would sort them, and a user reads the table's order.
    assert!(pos("`y`") < pos("`z`"), "{lines:?}");
}

/// Acceptance 6 of the issue: a plan that breaks nothing looks nothing up, however
/// many tables, columns and renames it has, and one broken table looks up its
/// failing writes and maps nothing forward.
#[test]
fn a_healthy_plan_looks_nothing_up_however_many_renames_it_has() {
    let mut setup = String::new();
    for i in 0..500 {
        let columns: Vec<String> = (0..30).map(|j| format!("c{j}")).collect();
        setup.push_str(&format!("CREATE TABLE t{i}({}); ", columns.join(", ")));
    }
    let mut db = file(&setup);
    let c = db.connection();
    let before = resolution(c).expect("before");
    let mut renamed = Renamed::default();
    for i in 0..1000 {
        renamed
            .columns
            .push(("zz".into(), format!("z{i}"), format!("y{i}")));
    }
    let named = || super::RENAMED_PARTS.with(std::cell::Cell::get);
    let answered = || super::answer::ANSWERED.with(std::cell::Cell::get);
    let (start, looked) = (named(), answered());
    let healthy = resolution(c).expect("same").new_since(&before, &renamed);
    assert!(healthy.is_empty(), "{healthy:?}");
    assert_eq!(
        (named() - start, answered() - looked),
        (0, 0),
        "nothing is named or looked up"
    );
    // Negative: one broken table, and its 30 columns and 3 rowid names are looked up.
    c.execute_batch(&format!(
        "CREATE TRIGGER g AFTER UPDATE ON t0 {BROKEN_BODY}"
    ))
    .expect("plan");
    let after = resolution(c).expect("after");
    let (start, looked) = (named(), answered());
    assert_eq!(after.new_since(&before, &renamed).len(), 1);
    assert_eq!((named() - start, answered() - looked), (0, 33));
}

/// The renames are indexed once, on the first write that fails, however many
/// writes fail and however many renames there are (round 2 of #3405: a scan of
/// the renames for each failing write cost `writes x renames`; measured with
/// 500 tables of 30 columns, all failing before and after, and 1,000 renames, it
/// was 45 ms in debug with no renames and 181 ms with them, and the code it
/// replaced paid the same). Counted and not timed: the entries visited are the
/// number of renames, once, and a healthy plan visits none.
#[test]
fn the_renames_are_indexed_once_however_many_writes_fail() {
    let mut setup = String::new();
    for i in 0..50 {
        let columns: Vec<String> = (0..30).map(|j| format!("c{j}")).collect();
        setup.push_str(&format!(
            "CREATE TABLE t{i}({}); CREATE TRIGGER g{i} AFTER UPDATE ON t{i} {BROKEN_BODY}; ",
            columns.join(", ")
        ));
    }
    let mut db = file(&setup);
    let c = db.connection();
    // A connection that may not write asks no trigger alone, so each write fails.
    c.execute_batch("PRAGMA query_only = ON")
        .expect("read only");
    let before = resolution(c).expect("before");
    let after = resolution(c).expect("after");
    let mut renamed = Renamed::default();
    for i in 0..200 {
        let table = format!("t{}", i % 50);
        renamed
            .columns
            .push((table, format!("old{i}"), format!("new{i}")));
    }
    let built = || super::answer::BACKWARD_BUILT.with(std::cell::Cell::get);
    let visited = || super::answer::RENAMES_VISITED.with(std::cell::Cell::get);
    let answered = || super::answer::ANSWERED.with(std::cell::Cell::get);
    let (b, v, a) = (built(), visited(), answered());
    assert!(after.new_since(&before, &renamed).is_empty());
    assert_eq!(answered() - a, 50 * 33, "every failing write is looked up");
    assert_eq!(built() - b, 1, "the renames are indexed once");
    assert_eq!(
        visited() - v,
        200,
        "and each entry is visited once, not once a write"
    );
    // Negative: a plan that breaks nothing indexes nothing.
    let mut healthy = file("CREATE TABLE t(a)");
    let c = healthy.connection();
    let before = resolution(c).expect("before");
    let (b, v) = (built(), visited());
    assert!(
        resolution(c)
            .expect("same")
            .new_since(&before, &renamed)
            .is_empty()
    );
    assert_eq!((built() - b, visited() - v), (0, 0));
}

/// A plan that **edits** a view's trigger so that it no longer serves a name is
/// told by a note (the maintainer's cell M5, amended 2026-12-10): the trigger is
/// still there, and what it no longer does is not what a drop says. Measured on the
/// engine: with `INSTEAD OF UPDATE OF a, b` cut to `OF a`, the update of `b`
/// compiled before and is refused as the view's own after, which is no failure,
/// and `origin/master` says nothing of it. The note is the same on a connection
/// that may write and on one that may not: it needs no trigger asked alone.
#[test]
fn a_view_trigger_the_plan_edits_so_it_no_longer_serves_a_write_is_told_by_a_note() {
    let setup = "CREATE TABLE t(a, b); CREATE VIEW v AS SELECT a, b FROM t; \
                 CREATE TRIGGER g INSTEAD OF UPDATE OF a, b ON v BEGIN UPDATE t SET a = 1; END";
    let edit = "DROP TRIGGER g; \
                CREATE TRIGGER g INSTEAD OF UPDATE OF a ON v BEGIN UPDATE t SET a = 1; END";
    let mut db = file(setup);
    let c = db.connection();
    let before = resolution(c).expect("before");
    c.execute_batch(edit).expect("plan");
    let after = resolution(c).expect("after");
    let was = |r: &Resolution, name| answer_of(r, "v", "update", Some(name));
    let served = Before::Served(Still::There(vec!["g".to_owned()]));
    assert_eq!(was(&before, "b"), served);
    assert_eq!(was(&after, "b"), Before::Was(Written::RefusedAsView));
    // The name it still serves is untouched.
    assert_eq!(was(&after, "a"), served);
    let none = Renamed::default();
    let line = "an update of `v` (setting `b`) is refused after the plan, though the view took \
                it before it: the plan changed the trigger `g` so that it no longer fires for it";
    for only in [false, true] {
        assert_eq!(unserved(setup, &[], edit, only), vec![line], "{only}");
        // It is a note: no refusal, and not one of the notes of what could not be asked.
        assert_eq!(
            told(setup, &[], edit, &none, only),
            (vec![], vec![]),
            "{only}"
        );
    }
    // Negative: the edited trigger still serves `a`, and a broken body there is
    // the plan's, on a connection that isolates and on one that does not.
    let broken = "DROP TRIGGER g; CREATE TRIGGER g INSTEAD OF UPDATE OF a ON v BEGIN INSERT INTO gone VALUES (1); END";
    let (new, notes) = told(setup, &[], broken, &none, false);
    assert!(notes.is_empty(), "{notes:?}");
    assert!(
        new.len() == 1 && new[0].starts_with("the trigger `g` on `v`"),
        "{new:?}"
    );
    let (new, notes) = told(setup, &[], broken, &none, true);
    assert!(notes.is_empty(), "{notes:?}");
    assert!(
        new.len() == 1 && new[0].starts_with("an update of `v` (setting `a`)"),
        "{new:?}"
    );
}

const WITH_VIEW: &str = "CREATE TABLE t(a, b, c); CREATE VIEW v AS SELECT * FROM t;";

fn update_trigger(name: &str, of: &str) -> String {
    format!(
        "CREATE TRIGGER {name} INSTEAD OF UPDATE {of} ON v BEGIN UPDATE t SET a = new.a WHERE a = old.a; END;"
    )
}

fn insert_trigger(name: &str) -> String {
    format!(
        "CREATE TRIGGER {name} INSTEAD OF INSERT ON v BEGIN INSERT INTO t(a) VALUES (new.a); END;"
    )
}

/// Every case is told the same on a connection that may write and on one that
/// may not, so the helper asks both.
fn unserved_both(setup: &str, plan: &str) -> Vec<String> {
    let said = unserved(setup, &[], plan, false);
    assert_eq!(said, unserved(setup, &[], plan, true), "{plan}");
    said
}

/// The other half of M5: a plan that **drops** the trigger that served a write
/// declares it, and says nothing, whatever else the view has.
#[test]
fn a_dropped_trigger_leaves_the_writes_it_served_unsaid() {
    let one = format!("{WITH_VIEW}{}", update_trigger("u", "OF a, b"));
    assert!(unserved_both(&one, "DROP TRIGGER u").is_empty());
    // Two triggers, the only one that served `b` dropped: the one kept never did.
    let two = format!(
        "{WITH_VIEW}{}{}",
        update_trigger("u1", "OF a"),
        update_trigger("u2", "OF b")
    );
    assert!(unserved_both(&two, "DROP TRIGGER u2").is_empty());
    // The insert trigger replaced by an update one under a new name: the insert
    // trigger was dropped.
    let insert = format!("{WITH_VIEW}{}", insert_trigger("i"));
    let swap = format!("DROP TRIGGER i; {}", update_trigger("u", ""));
    assert!(unserved_both(&insert, &swap).is_empty());
    // Negative: the same triggers, one of them cut and not dropped, say it.
    let cut = format!("DROP TRIGGER u1; {}", update_trigger("u1", "OF b"));
    assert_eq!(unserved_both(&two, &cut).len(), 1);
}

/// Of two triggers that served a write, the note names the one that stayed.
#[test]
fn of_two_triggers_that_served_a_write_the_note_names_the_one_that_stayed() {
    let setup = format!(
        "{WITH_VIEW}{}{}",
        update_trigger("u1", "OF a, b"),
        update_trigger("u2", "OF b")
    );
    let plan = format!(
        "DROP TRIGGER u1; DROP TRIGGER u2; {}",
        update_trigger("u1", "OF a")
    );
    let said = unserved_both(&setup, &plan);
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(
        said[0].starts_with("an update of `v` (setting `b`) is refused after the plan")
            && said[0].contains("the trigger `u1` so that")
            && !said[0].contains("u2"),
        "{said:?}"
    );
    // Negative: both served it and both stayed, so both are named, once.
    let both = format!(
        "DROP TRIGGER u1; DROP TRIGGER u2; {}{}",
        update_trigger("u1", "OF a"),
        update_trigger("u2", "OF c")
    );
    let said = unserved_both(&setup, &both);
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(
        said[0].contains("the triggers `u1`, `u2` so that they no longer fire"),
        "{said:?}"
    );
}

/// A trigger changed to another event no longer serves what it served, though the
/// kind of write has no list to cut; made again under another name it is a drop.
#[test]
fn a_trigger_changed_to_another_event_is_told_and_one_made_again_under_another_name_is_not() {
    let update = format!("{WITH_VIEW}{}", update_trigger("u", ""));
    let to_delete = "DROP TRIGGER u; CREATE TRIGGER u INSTEAD OF DELETE ON v BEGIN DELETE FROM t WHERE a = old.a; END";
    let said = unserved_both(&update, to_delete);
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(
        said[0].starts_with("an update of `v` (setting `a`, `b`, `c`, `rowid`, `_rowid_`, `oid`) is refused after the plan"),
        "{said:?}"
    );
    let insert = format!("{WITH_VIEW}{}", insert_trigger("i"));
    let same_name = format!("DROP TRIGGER i; {}", update_trigger("i", ""));
    let said = unserved_both(&insert, &same_name);
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(
        said[0].starts_with("an insert into `v` is refused after the plan"),
        "{said:?}"
    );
    // Negative: the stated limit (DEC-3379.1, N4). Dropped and made again under
    // another name with a narrower list, it is a drop and an add, and says nothing.
    let narrow = format!("{WITH_VIEW}{}", update_trigger("u", "OF a, b"));
    let renamed = format!("DROP TRIGGER u; {}", update_trigger("u2", "OF a"));
    assert!(unserved_both(&narrow, &renamed).is_empty());
}

/// A trigger is the same trigger by its name on the same view: one that moved to
/// another view is not there, and a name in another case is.
#[test]
fn a_trigger_is_the_same_by_its_folded_name_on_the_same_view() {
    let setup = format!(
        "{WITH_VIEW} CREATE VIEW w AS SELECT * FROM t; {}\
         CREATE TRIGGER d INSTEAD OF DELETE ON v BEGIN DELETE FROM t WHERE a = old.a; END;",
        update_trigger("u", "OF a, b")
    );
    // `u` moved to `w`, and `v` keeps `d`: what served `v` is gone.
    let moved = "DROP TRIGGER u; CREATE TRIGGER u INSTEAD OF UPDATE OF a, b ON w BEGIN UPDATE t SET a = new.a WHERE a = old.a; END";
    assert!(unserved_both(&setup, moved).is_empty());
    // Negative: made again on `v` in another case and narrower, it is the same.
    let again = format!("DROP TRIGGER u; {}", update_trigger("U", "OF a"));
    let said = unserved_both(&setup, &again);
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(said[0].contains("the trigger `U` so that"), "{said:?}");
}

/// A view dropped and made again takes its triggers with it; a trigger made again
/// narrower is told, one made again as it was refuses nothing, and one not made
/// again was dropped.
#[test]
fn a_view_made_again_is_told_only_where_a_trigger_is_made_again_narrower() {
    let setup = format!("{WITH_VIEW}{}", update_trigger("u", "OF a, b"));
    let remake = "DROP VIEW v; CREATE VIEW v AS SELECT * FROM t;";
    let narrower = format!("{remake} {}", update_trigger("u", "OF a"));
    let said = unserved_both(&setup, &narrower);
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(
        said[0].starts_with("an update of `v` (setting `b`)"),
        "{said:?}"
    );
    let same = format!("{remake} {}", update_trigger("u", "OF a, b"));
    assert!(unserved_both(&setup, &same).is_empty());
    // Negative: no trigger made again.
    assert!(unserved_both(&setup, remake).is_empty());
}

/// A write whose server cannot be named is not told: a head the reader cannot
/// parse served it (the stated limit, DEC-3379.1, N7).
#[test]
fn a_write_served_by_a_head_that_is_not_read_is_not_told() {
    let setup = format!("{WITH_VIEW}{}", update_trigger("u", "OF a, b"));
    let edit = format!("DROP TRIGGER u; {}", update_trigger("u", "OF a"));
    for only in [false, true] {
        assert!(unserved(&setup, &["u"], &edit, only).is_empty(), "{only}");
        assert!(
            unserved(&setup, &["u"], "DROP TRIGGER u", only).is_empty(),
            "{only}"
        );
    }
    // Negative: the same edit with the head read is told.
    assert_eq!(unserved_both(&setup, &edit).len(), 1);
}

/// One line for each view, kind of write and set of triggers.
#[test]
fn the_writes_a_trigger_stops_serving_are_one_line_for_one_set_of_triggers() {
    let one = format!("{WITH_VIEW}{}", update_trigger("u1", "OF a, b, c"));
    let cut = format!("DROP TRIGGER u1; {}", update_trigger("u1", "OF a"));
    let said = unserved_both(&one, &cut);
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(
        said[0].starts_with("an update of `v` (setting `b`, `c`)"),
        "{said:?}"
    );
    // Negative: two names, two triggers, two lines, in the order they were asked.
    let two = format!(
        "{WITH_VIEW}{}{}",
        update_trigger("u1", "OF a, b"),
        update_trigger("u2", "OF a, c")
    );
    let cut = format!(
        "DROP TRIGGER u1; DROP TRIGGER u2; {}{}",
        update_trigger("u1", "OF a"),
        update_trigger("u2", "OF a")
    );
    let said = unserved_both(&two, &cut);
    assert_eq!(said.len(), 2, "{said:?}");
    assert!(
        said[0].starts_with("an update of `v` (setting `b`)") && said[0].contains("`u1`"),
        "{said:?}"
    );
    assert!(
        said[1].starts_with("an update of `v` (setting `c`)") && said[1].contains("`u2`"),
        "{said:?}"
    );
}

/// Every name in the line is escaped: a trigger or a view named with a line feed
/// or an escape character cannot move or hide what the line says.
#[test]
fn the_names_in_the_line_are_escaped() {
    let setup = "CREATE TABLE t(a, b); CREATE VIEW \"v\nx\" AS SELECT * FROM t; \
                 CREATE TRIGGER \"u\nx\u{1b}\" INSTEAD OF UPDATE OF a, b ON \"v\nx\" \
                 BEGIN UPDATE t SET a = 1; END";
    let plan = "DROP TRIGGER \"u\nx\u{1b}\"; \
                CREATE TRIGGER \"u\nx\u{1b}\" INSTEAD OF UPDATE OF a ON \"v\nx\" BEGIN UPDATE t SET a = 1; END";
    let said = unserved_both(setup, plan);
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(
        !said[0].contains(['\n', '\u{1b}'])
            && said[0].contains("`v\\nx`")
            && said[0].contains("`u\\nx\\u{1b}`"),
        "{said:?}"
    );
}

/// What a plan that changes no trigger of a view costs, in counts and not in time:
/// the lists of triggers are compared for each view that has one, and no write is
/// looked up, however many writes the views refuse. A plan that changes the
/// triggers of one view looks up that view's refused writes and no other's.
#[test]
fn a_plan_that_changes_no_view_trigger_looks_up_no_write() {
    let mut setup = String::new();
    for i in 0..50 {
        setup.push_str(&format!(
            "CREATE TABLE t{i}(a, b); CREATE VIEW v{i} AS SELECT * FROM t{i}; \
             CREATE TRIGGER d{i} INSTEAD OF DELETE ON v{i} BEGIN DELETE FROM t{i}; END; "
        ));
    }
    let mut db = file(&setup);
    let c = db.connection();
    let before = resolution(c).expect("before");
    let answered = || super::answer::ANSWERED.with(std::cell::Cell::get);
    let compared = || super::answer::LISTS_COMPARED.with(std::cell::Cell::get);
    let built = || super::answer::BACKWARD_BUILT.with(std::cell::Cell::get);
    // Nothing of any view changes, a body included: each of the 50 lists is
    // compared, and no write and no rename is looked up.
    c.execute_batch(
        "CREATE TABLE zz(x); DROP TRIGGER d5; \
         CREATE TRIGGER d5 INSTEAD OF DELETE ON v5 BEGIN DELETE FROM t5 WHERE a = old.a; END",
    )
    .expect("plan");
    let after = resolution(c).expect("after");
    let (a, l, b) = (answered(), compared(), built());
    assert!(after.unserved(&before, &Renamed::default()).is_empty());
    assert_eq!((answered() - a, compared() - l, built() - b), (0, 50, 0));
    // Negative: one view's trigger serves another write now. Its six refused
    // writes (the insert, the delete, the update of `b` and the three names of the
    // rowid) are looked up, and the 49 others' two hundred and ninety-four are not.
    c.execute_batch(
        "DROP TRIGGER d17; \
         CREATE TRIGGER d17 INSTEAD OF UPDATE OF a ON v17 BEGIN UPDATE t17 SET a = new.a; END",
    )
    .expect("plan");
    let after = resolution(c).expect("after");
    let (a, l, b) = (answered(), compared(), built());
    let said = after.unserved(&before, &Renamed::default());
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(said[0].starts_with("a delete from `v17`"), "{said:?}");
    assert_eq!((answered() - a, compared() - l, built() - b), (6, 50, 1));
}

// ---- #3379, step 2: one answer for a trigger (DEC-3379.2) ----

/// Every answer a trigger can make, in the order of the table's columns.
fn all_triggered() -> [Triggered; 3] {
    [
        Triggered::Failed("the engine's words".to_owned()),
        Triggered::Worked,
        Triggered::Unknown,
    ]
}

fn triggered_label(triggered: &Triggered) -> &'static str {
    match triggered {
        Triggered::Worked => "Worked",
        Triggered::Failed(_) => "Failed",
        Triggered::Unknown => "Unknown",
    }
}

/// The rows of the table, each named by an exhaustive match, so that a new
/// variant of `BeforeTrigger` does not compile until it is.
fn trigger_row_label(before: &BeforeTrigger) -> &'static str {
    match before {
        BeforeTrigger::Was(Triggered::Worked) => "Was(Worked)",
        BeforeTrigger::Was(Triggered::Failed(_)) => "Was(Failed)",
        BeforeTrigger::Was(Triggered::Unknown) => "Was(Unknown)",
        BeforeTrigger::NoSuchTrigger => "NoSuchTrigger",
    }
}

fn all_before_trigger() -> Vec<BeforeTrigger> {
    let was = [
        Triggered::Worked,
        Triggered::Failed("the engine's words".to_owned()),
        Triggered::Unknown,
    ]
    .map(BeforeTrigger::Was);
    was.into_iter()
        .chain([BeforeTrigger::NoSuchTrigger])
        .collect()
}

const TRIGGER_GRID: &str = "<!-- trigger-grid -->";

/// Where the table of DEC-3379.2 differs from `verdict_of_trigger`, one line each.
fn trigger_grid_disagreements(record: &str) -> Vec<String> {
    let after = all_triggered();
    let columns: Vec<&str> = after.iter().map(triggered_label).collect();
    let computed: Vec<(&str, Vec<&str>)> = all_before_trigger()
        .iter()
        .map(|was| {
            let cells = after.iter().map(|now| letter(verdict_of_trigger(was, now)));
            (trigger_row_label(was), cells.collect())
        })
        .collect();
    grid_differs(record, TRIGGER_GRID, &columns, &computed)
}

#[test]
fn the_trigger_verdict_is_the_table_of_the_decision_record() {
    let wrong = trigger_grid_disagreements(&record());
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn a_trigger_table_that_differs_from_the_verdict_is_found() {
    // Negative: one cell changed, a row renamed and a column renamed are each
    // found, so the product test cannot pass on a table that has drifted. The
    // edit is made in the trigger's block, after its marker: the table of
    // DEC-3379.1 has rows of the same names.
    let record = record();
    let edit = |start: &str, from: &str, to: &str| {
        let (head, tail) = record.split_once(TRIGGER_GRID).expect("a marker");
        let line = tail
            .lines()
            .find(|line| line.starts_with(start))
            .expect(start);
        format!(
            "{head}{TRIGGER_GRID}{}",
            tail.replacen(line, &line.replacen(from, to, 1), 1)
        )
    };
    let cell = trigger_grid_disagreements(&edit("Was(Failed)", "O", "P"));
    assert_eq!(cell.len(), 1, "{cell:?}");
    assert!(cell[0].contains("Was(Failed) x Failed"), "{cell:?}");
    // The one cell that is a note, made a silence, is found.
    assert_eq!(
        trigger_grid_disagreements(&edit("Was(Unknown)", "N", "S")).len(),
        1
    );
    assert!(
        !trigger_grid_disagreements(&edit("NoSuchTrigger", "NoSuchTrigger", "NoSuchTriggerX"))
            .is_empty()
    );
    assert!(!trigger_grid_disagreements(&edit("before/after", "Failed", "Broken")).is_empty());
    // A row cut short, and one with a cell too many, are each found.
    let short = trigger_grid_disagreements(&edit("Was(Unknown)", "N      S      S", "N"));
    assert_eq!(short.len(), 1, "{short:?}");
    assert!(
        short[0].starts_with("Was(Unknown): the record has 1 cells"),
        "{short:?}"
    );
    let long = trigger_grid_disagreements(&edit("Was(Unknown)", "N", "N S"));
    assert_eq!(long.len(), 1, "{long:?}");
    assert!(
        long[0].starts_with("Was(Unknown): the record has 4 cells"),
        "{long:?}"
    );
}

/// What a trigger answered when a database was asked (no renames), on a
/// connection that may write or one that may not.
fn trigger_state(
    setup: &str,
    unread: &[&str],
    read_only: bool,
    owner: &str,
    name: &str,
) -> BeforeTrigger {
    let mut db = file(setup);
    unread_heads(&mut db, unread);
    if read_only {
        db.connection()
            .execute_batch("PRAGMA query_only = ON")
            .expect("read only");
    }
    let found = resolution(db.connection()).expect("asked");
    let none = Backward::of(&Renamed::default());
    found.relations.trigger(&none, owner, name)
}

const NO_TABLE: &str = "no such table: main.gone";

/// What a trigger answered in a resolution already made (no renames).
fn trigger_of(found: &Resolution, owner: &str, name: &str) -> BeforeTrigger {
    found
        .relations
        .trigger(&Backward::of(&Renamed::default()), owner, name)
}

#[test]
fn a_trigger_that_worked_or_was_not_asked_is_answered_worked_and_one_that_fails_alone_failed() {
    // g1 breaks the update of `a`, so the owner has a failing write: g2 compiles
    // alone (that write fails for g1's reason), `ok` is proven by the insert, and
    // `idle` is dormant (it lists a name the table has not, so no write fires it).
    let setup = "CREATE TABLE t(a); \
        CREATE TRIGGER g1 AFTER UPDATE OF a ON t BEGIN INSERT INTO gone VALUES (1); END; \
        CREATE TRIGGER g2 AFTER UPDATE OF a ON t BEGIN SELECT 1; END; \
        CREATE TRIGGER ok AFTER INSERT ON t BEGIN SELECT 1; END; \
        CREATE TRIGGER idle AFTER UPDATE OF zz ON t BEGIN INSERT INTO gone VALUES (1); END";
    let state = |name: &str| trigger_state(setup, &[], false, "t", name);
    let BeforeTrigger::Was(Triggered::Failed(words)) = state("g1") else {
        panic!("g1 fails alone, in the engine's words");
    };
    assert!(words.contains(NO_TABLE), "{words}");
    for worked in ["g2", "ok", "idle"] {
        assert_eq!(
            state(worked),
            BeforeTrigger::Was(Triggered::Worked),
            "{worked}"
        );
    }
    // The name is folded, and the owner too.
    assert_eq!(
        trigger_state(setup, &[], false, "T", "OK"),
        BeforeTrigger::Was(Triggered::Worked)
    );
    // Negative: a name no trigger has is no such trigger, not a trigger that worked;
    // and a healthy owner's trigger worked without being asked alone.
    assert_eq!(state("nope"), BeforeTrigger::NoSuchTrigger);
    assert_eq!(
        trigger_state(
            "CREATE TABLE t(a); CREATE TRIGGER g AFTER INSERT ON t BEGIN SELECT 1; END",
            &[],
            false,
            "t",
            "g"
        ),
        BeforeTrigger::Was(Triggered::Worked)
    );
    assert_eq!(
        trigger_state(setup, &[], false, "other", "g1"),
        BeforeTrigger::NoSuchTrigger,
        "a trigger is the relation's and its name"
    );
}

#[test]
fn a_trigger_that_could_not_be_asked_is_answered_unknown_whatever_the_reason() {
    let broken = "CREATE TABLE t(a); \
        CREATE TRIGGER g AFTER INSERT ON t BEGIN INSERT INTO gone VALUES (1); END";
    let unknown = BeforeTrigger::Was(Triggered::Unknown);
    // Its head is not read.
    assert_eq!(trigger_state(broken, &["g"], false, "t", "g"), unknown);
    // Its relation is not read: a view that does not resolve.
    let view = "CREATE TABLE s(a); CREATE VIEW v AS SELECT a FROM s; \
        CREATE TRIGGER g INSTEAD OF INSERT ON v BEGIN SELECT 1; END; DROP TABLE s";
    assert_eq!(trigger_state(view, &[], false, "v", "g"), unknown);
    // The connection may not write, so it cannot be asked alone.
    assert_eq!(trigger_state(broken, &[], true, "t", "g"), unknown);
    // The writes fail with every trigger silent, so it cannot be judged.
    let cascade = "PRAGMA foreign_keys = ON; CREATE TABLE p(id integer PRIMARY KEY); \
        CREATE TABLE h(n); CREATE TABLE c(p REFERENCES p(id) ON DELETE CASCADE); \
        CREATE TRIGGER cd AFTER DELETE ON c BEGIN INSERT INTO gone VALUES (1); END; \
        CREATE TRIGGER pd AFTER DELETE ON p BEGIN INSERT INTO h VALUES (1); END";
    assert_eq!(trigger_state(cascade, &[], false, "p", "pd"), unknown);
    // Negative: the same triggers, where they can be asked, answer what they did.
    assert!(matches!(
        trigger_state(broken, &[], false, "t", "g"),
        BeforeTrigger::Was(Triggered::Failed(_))
    ));
    assert_eq!(
        trigger_state(
            "CREATE TABLE t(a); CREATE TRIGGER g AFTER INSERT ON t BEGIN SELECT 1; END",
            &[],
            true,
            "t",
            "g"
        ),
        BeforeTrigger::Was(Triggered::Worked),
        "a healthy owner's trigger needs no asking alone, even where it cannot be"
    );
}

/// No database the engine loads has a trigger that no relation of the listing
/// owns (a row of the schema whose table is gone is refused as malformed), so the
/// record of one is tried on its own: it is found by its owner and name, folded.
#[test]
fn a_trigger_no_relation_owns_is_answered_unknown_and_is_found_by_its_owner_and_name() {
    let mut book = super::answer::Book::default();
    book.stray("Ghost", "G");
    let none = Backward::of(&Renamed::default());
    assert_eq!(
        book.trigger(&none, "ghost", "g"),
        BeforeTrigger::Was(Triggered::Unknown)
    );
    // Negative: another owner, or another name, is no such trigger.
    assert_eq!(book.trigger(&none, "t", "g"), BeforeTrigger::NoSuchTrigger);
    assert_eq!(
        book.trigger(&none, "ghost", "h"),
        BeforeTrigger::NoSuchTrigger
    );
}

const BROKEN_ON_T: &str = "CREATE TABLE t(a, b); \
    CREATE TRIGGER g AFTER INSERT ON t BEGIN INSERT INTO gone VALUES (1); END";

/// A trigger is looked up where it was: under the names the plan gave its table,
/// by its folded name, and a trigger is its relation's and its name's.
#[test]
fn a_trigger_is_looked_up_under_the_names_the_plan_gave() {
    let rename = "PRAGMA legacy_alter_table = ON; ALTER TABLE t RENAME TO u";
    let renamed = Renamed {
        tables: vec![("t".to_owned(), "u".to_owned())],
        columns: Vec::new(),
    };
    // The table is renamed and the trigger goes with it: it was broken before.
    let (new, notes) = asked_renamed(BROKEN_ON_T, rename, &renamed);
    assert!(
        (new.is_empty(), notes.is_empty()) == (true, true),
        "{new:?} {notes:?}"
    );
    // Negative: the rename not given to the comparison, `u` is a table the plan
    // makes and its trigger is the plan's.
    let (new, _) = asked_renamed(BROKEN_ON_T, rename, &Renamed::default());
    names_one(&new, "g", "u", NO_TABLE);
    // The trigger moved to another table is a new trigger on it, and the plan's.
    let moved = format!("{BROKEN_ON_T}; CREATE TABLE w(x)");
    let (new, _) = asked_renamed(
        &moved,
        "DROP TRIGGER g; CREATE TRIGGER g AFTER INSERT ON w BEGIN INSERT INTO gone VALUES (1); END",
        &Renamed::default(),
    );
    names_one(&new, "g", "w", NO_TABLE);
    // A name a rename left is a new thing: `t` renamed `u`, another `t` made, and
    // the trigger put on it.
    let (new, _) = asked_renamed(
        BROKEN_ON_T,
        "PRAGMA legacy_alter_table = ON; ALTER TABLE t RENAME TO u; CREATE TABLE t(a, b); \
         DROP TRIGGER g; \
         CREATE TRIGGER g AFTER INSERT ON t BEGIN INSERT INTO gone VALUES (1); END",
        &renamed,
    );
    names_one(&new, "g", "t", NO_TABLE);
    // Negative: a table dropped and made again with the same trigger, broken as
    // it was, is the same trigger by its relation and its name: old.
    let (new, notes) = asked_renamed(
        BROKEN_ON_T,
        "DROP TABLE t; CREATE TABLE t(a, b); \
         CREATE TRIGGER g AFTER INSERT ON t BEGIN INSERT INTO gone VALUES (1); END",
        &Renamed::default(),
    );
    assert!(
        (new.is_empty(), notes.is_empty()) == (true, true),
        "{new:?} {notes:?}"
    );
}

/// A trigger that fails alone is told where its finding stood in the list of what
/// does not resolve: after the views and defaults, before the update lists and the
/// writes. The order is what a user reads, and no test pinned it.
#[test]
fn a_trigger_line_keeps_its_place_among_the_findings() {
    let setup = "CREATE TABLE t(a, b); CREATE TABLE s(x); CREATE VIEW vw AS SELECT x FROM s";
    let plan = "DROP TABLE s; \
        CREATE TRIGGER n AFTER INSERT ON t BEGIN INSERT INTO gone VALUES (1); END; \
        CREATE TRIGGER lst AFTER UPDATE OF nope ON t BEGIN SELECT 1; END";
    let (before, after) = before_and_after(setup, &[], plan, false);
    let new = after.new_since(&before, &Renamed::default());
    let at = |lines: &[String], needle: &str| {
        lines
            .iter()
            .position(|line| line.contains(needle))
            .unwrap_or_else(|| panic!("{needle}: {lines:?}"))
    };
    assert_eq!(new.len(), 3, "{new:?}");
    assert!(
        at(&new, "`vw`") < at(&new, "`n`") && at(&new, "`n`") < at(&new, "`lst`"),
        "{new:?}"
    );
    // The same order in the lines of what was already broken.
    let (_, still) = before_and_after(setup, &[], plan, false);
    let lines = still.failing();
    assert!(
        at(&lines, "`vw`") < at(&lines, "`n`") && at(&lines, "`n`") < at(&lines, "`lst`"),
        "{lines:?}"
    );
    // Negative: a plan that breaks only a trigger says only it.
    let (before, after) = before_and_after(
        "CREATE TABLE t(a, b)",
        &[],
        "CREATE TRIGGER n AFTER INSERT ON t BEGIN INSERT INTO gone VALUES (1); END",
        false,
    );
    names_one(
        &after.new_since(&before, &Renamed::default()),
        "n",
        "t",
        NO_TABLE,
    );
}

/// A stated limit of #3427 (an unread head), told as it is: a trigger whose head
/// was not read before the plan and that fails after it is a note (it could not be
/// asked), and the write of the column the plan adds, which it fires and which
/// fails in the same words, is a refusal (the kind worked). One break, twice. With
/// the head read the trigger worked, its line is the refusal, and the write's is
/// not told.
#[test]
fn an_unread_head_beside_a_woken_trigger_tells_one_break_twice_and_a_read_one_once() {
    let setup = format!("CREATE TABLE t(a); CREATE TRIGGER g AFTER UPDATE OF c ON t {BROKEN_BODY}");
    let plan = format!(
        "ALTER TABLE t ADD COLUMN c; DROP TRIGGER g; \
         CREATE TRIGGER g AFTER UPDATE OF c ON t {BROKEN_BODY}"
    );
    let none = Renamed::default();
    let (new, notes) = told(&setup, &["g"], &plan, &none, false);
    assert_eq!(new.len(), 1, "{new:?}");
    assert!(
        new[0].starts_with("an update of `t` (setting `c`)"),
        "{new:?}"
    );
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert!(
        notes[0].starts_with("trigger `g` on `t` does not resolve"),
        "{notes:?}"
    );
    // Where a trigger cannot be asked alone only the write is told.
    let (new, notes) = told(&setup, &["g"], &plan, &none, true);
    assert_eq!(new.len(), 1, "{new:?}");
    assert!(
        new[0].starts_with("an update of `t` (setting `c`)"),
        "{new:?}"
    );
    assert!(notes.is_empty(), "{notes:?}");
    // Negative: with the head read, the trigger's line is the refusal, once.
    let (new, notes) = told(&setup, &[], &plan, &none, false);
    names_one(&new, "g", "t", NO_TABLE);
    assert!(notes.is_empty(), "{notes:?}");
}

/// Acceptance 6 of the issue, for triggers: a plan that breaks nothing looks no
/// trigger up, however many triggers and renames it has, and one that breaks one
/// looks that trigger up once.
#[test]
fn a_healthy_plan_looks_no_trigger_up_however_many_renames_it_has() {
    let mut setup = String::new();
    for i in 0..500 {
        let columns: Vec<String> = (0..30).map(|j| format!("c{j}")).collect();
        setup.push_str(&format!(
            "CREATE TABLE t{i}({}); CREATE TRIGGER h{i} AFTER INSERT ON t{i} BEGIN SELECT 1; END; ",
            columns.join(", ")
        ));
    }
    let mut db = file(&setup);
    let c = db.connection();
    let before = resolution(c).expect("before");
    let mut renamed = Renamed::default();
    for i in 0..1000 {
        renamed
            .columns
            .push(("zz".into(), format!("z{i}"), format!("y{i}")));
    }
    let looked = || super::answer::TRIGGERS_ANSWERED.with(std::cell::Cell::get);
    let built = || super::answer::BACKWARD_BUILT.with(std::cell::Cell::get);
    let (l, b) = (looked(), built());
    let healthy = resolution(c).expect("same").new_since(&before, &renamed);
    assert!(healthy.is_empty(), "{healthy:?}");
    assert_eq!((looked() - l, built() - b), (0, 0));
    // Negative: one trigger breaks, and it is looked up once, by one index.
    c.execute_batch(&format!(
        "CREATE TRIGGER g AFTER UPDATE ON t0 {BROKEN_BODY}"
    ))
    .expect("plan");
    let after = resolution(c).expect("after");
    let (l, b) = (looked(), built());
    assert_eq!(after.new_since(&before, &renamed).len(), 1);
    assert_eq!((looked() - l, built() - b), (1, 1));
}

/// #3458, measured on `origin/master`: SQLite keeps the spelling of a trigger's
/// `ON` clause in `tbl_name` (`MYTABLE`), and every line master told of a trigger
/// that fails alone (the refusal, the line of what already fails, and the note)
/// named the relation as the catalog spells it (`MyTable`), as the lines of the
/// relation's writes do. The one line that names the trigger's own spelling is
/// the update-list finding, which is not told here.
#[test]
fn a_trigger_line_names_its_relation_as_the_catalog_spells_it() {
    let none = Renamed::default();
    let table = "CREATE TABLE MyTable(a)";
    let on = format!("CREATE TRIGGER g AFTER INSERT ON MYTABLE {BROKEN_BODY}");
    // The refusal and the line of what fails after the plan.
    let (before, after) = before_and_after(table, &[], &on, false);
    let new = after.new_since(&before, &none);
    names_one(&new, "g", "MyTable", NO_TABLE);
    assert!(!new[0].contains("MYTABLE"), "{new:?}");
    let failing = after.failing();
    assert_eq!(failing.len(), 1, "{failing:?}");
    assert!(
        failing[0].starts_with("trigger `g` on `MyTable` does not resolve"),
        "{failing:?}"
    );
    // The note: a trigger that could not be asked before the plan (its head is
    // not read) and fails after it.
    let setup = format!("{table}; {on}");
    let again = format!("DROP TRIGGER g; {on}");
    let (before, after) = before_and_after(&setup, &["g"], &again, false);
    let notes = after.not_compared(&before, &none);
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert!(
        notes[0].starts_with("trigger `g` on `MyTable` does not resolve"),
        "{notes:?}"
    );
    // A view's trigger the same way, named as the view is.
    let view = "CREATE TABLE t(a); CREATE VIEW MyV AS SELECT a FROM t";
    let plan = format!("CREATE TRIGGER g INSTEAD OF INSERT ON MYV {BROKEN_BODY}");
    let (before, after) = before_and_after(view, &[], &plan, false);
    names_one(&after.new_since(&before, &none), "g", "MyV", NO_TABLE);
    // Negative: the trigger's line stands for its write's under the case
    // difference, so the write is not told as well; where the trigger cannot be
    // asked alone (the connection may not write) there is no trigger line, and
    // the write is told, by the relation's name too.
    let (before, after) = before_and_after(table, &[], &on, true);
    let new = after.new_since(&before, &none);
    assert_eq!(new.len(), 1, "{new:?}");
    assert!(
        new[0].starts_with("an insert into `MyTable` does not compile after the plan"),
        "{new:?}"
    );
    assert!(!new[0].contains("MYTABLE"), "{new:?}");
    // Negative: a trigger that works says nothing, whatever its spelling.
    let fine = "CREATE TRIGGER g AFTER INSERT ON MYTABLE BEGIN SELECT 1; END";
    let (before, after) = before_and_after(table, &[], fine, false);
    assert!(after.new_since(&before, &none).is_empty());
}

/// #3458: a table's triggers cost the rehearsal their names and nothing else. No
/// [`Trigger`](super::answer::Trigger) (the head cloned, folded and sorted) is
/// built for one, in either snapshot of a plan, and a table holds none, so none
/// can be read as having an unread head. A view's are built, once each, because
/// they say which writes a plan stopped serving. The names are still kept: a
/// trigger of a table is answered by its name, and one that is not there is not.
#[test]
fn a_table_trigger_is_kept_by_its_name_and_builds_no_head() {
    let built = || super::answer::TRIGGERS_BUILT.with(std::cell::Cell::get);
    let list: Vec<String> = (0..60).map(|i| format!("c{i}")).collect();
    let columns = list.join(", ");
    let mut setup = format!("CREATE TABLE t({columns}); ");
    for i in 0..5 {
        setup.push_str(&format!(
            "CREATE TRIGGER h{i} AFTER UPDATE OF {columns} ON t BEGIN SELECT 1; END; "
        ));
    }
    let mut db = file(&setup);
    let before = built();
    let found = resolution(db.connection()).expect("asked");
    assert_eq!(built() - before, 0, "a table's triggers built a head");
    assert!(found.relations.triggers_of("t").is_empty());
    let was = |name: &str| trigger_of(&found, "t", name);
    assert_eq!(was("h3"), BeforeTrigger::Was(Triggered::Worked));
    assert_eq!(was("H4"), BeforeTrigger::Was(Triggered::Worked));
    // Negative: a name the table does not have is not one of its triggers.
    assert_eq!(was("h5"), BeforeTrigger::NoSuchTrigger);
    // Negative: a view's triggers are built once each, in the one snapshot.
    let mut db = file(
        "CREATE TABLE t(a, b); CREATE VIEW v AS SELECT a, b FROM t; \
         CREATE TRIGGER i INSTEAD OF INSERT ON v BEGIN SELECT 1; END; \
         CREATE TRIGGER u INSTEAD OF UPDATE OF a ON v BEGIN SELECT 1; END",
    );
    let before = built();
    let found = resolution(db.connection()).expect("asked");
    assert_eq!(built() - before, 2);
    assert_eq!(found.relations.triggers_of("v").len(), 2);
}

/// #3422: a view's triggers are the same by their folded name and their folded
/// head, so a plan that makes a trigger again in another case, or respells its
/// list, looks up no write of the view.
#[test]
fn a_view_trigger_made_again_in_another_case_or_respelled_is_no_change() {
    let setup = "CREATE TABLE t(a, b); CREATE VIEW v AS SELECT * FROM t; \
        CREATE TRIGGER Open_Upd INSTEAD OF UPDATE OF a, b ON v BEGIN UPDATE t SET a = new.a; END";
    let answered = || super::answer::ANSWERED.with(std::cell::Cell::get);
    let said = |plan: &str| {
        let mut db = file(setup);
        let c = db.connection();
        let before = resolution(c).expect("before");
        c.execute_batch(plan).expect("plan");
        let after = resolution(c).expect("after");
        let start = answered();
        let said = after.unserved(&before, &Renamed::default());
        (said, answered() - start)
    };
    for (what, plan) in [
        (
            "another case of the name",
            "DROP TRIGGER Open_Upd; CREATE TRIGGER open_upd INSTEAD OF UPDATE OF a, b ON v \
             BEGIN UPDATE t SET a = new.a; END",
        ),
        (
            "another spelling of the list",
            "DROP TRIGGER Open_Upd; CREATE TRIGGER Open_Upd INSTEAD OF UPDATE OF B, \"A\", a ON v \
             BEGIN UPDATE t SET a = new.a; END",
        ),
    ] {
        let (lines, looked) = said(plan);
        assert!(
            lines.is_empty() && looked == 0,
            "{what}: {lines:?} {looked}"
        );
    }
    // Negative: a list that loses a name is a change, and the update of the name
    // it lost is told.
    let (lines, looked) = said(
        "DROP TRIGGER Open_Upd; CREATE TRIGGER Open_Upd INSTEAD OF UPDATE OF a ON v \
         BEGIN UPDATE t SET a = new.a; END",
    );
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(
        lines[0].starts_with("an update of `v` (setting `b`)"),
        "{lines:?}"
    );
    assert!(looked > 0);
}

// ---- #3427: the head of every trigger the engine loads is read (DEC-3427.1) ----

/// The edits of the catalog by hand that the engine loads and fires and never
/// stores itself and the head reads, each written in place of `CREATE TRIGGER`.
const HAND_EDITS: [&str; 3] = [
    "CREATE TRIGGER IF NOT EXISTS",
    "create trigger if not exists",
    "CREATE TRIGGER If Not Exists",
];

/// The edit that leaves a head unread, the input a file can hold: a `TEMP` text.
const UNREAD_EDIT: &str = "CREATE TEMP TRIGGER";

/// The edits the engine loads and the head does not read: `TEMP` makes the stored
/// text a temporary trigger when the rehearsal replays it.
const UNREAD_EDITS: [&str; 3] = [
    "CREATE TEMP TRIGGER",
    "CREATE TEMPORARY TRIGGER",
    "CREATE TEMP TRIGGER IF NOT EXISTS",
];

/// The issue's first case, on a catalog edited by hand: an old break behind a
/// trigger that serves every update, a plan that adds a column and the insert
/// trigger its body needs. With the head read the trigger fires, the update
/// failed before the plan, and the new name is a note beside a kind that failed:
/// not the plan's, on a connection that may write and one that may not, as with
/// every head read. Negative: the same catalog edited to be unread (the answers
/// DEC-3379.1 keeps for one, N12) still refuses the new name.
#[test]
fn the_issues_first_case_is_not_the_plans_beside_a_head_the_catalog_was_edited_to_hide() {
    let setup = "CREATE TABLE t(a); CREATE VIEW v AS SELECT * FROM t; \
                 CREATE TRIGGER u INSTEAD OF UPDATE ON v BEGIN \
                 INSERT INTO v(a) VALUES (1); UPDATE gone2 SET x = 1; END";
    let plan = "ALTER TABLE t ADD COLUMN c; CREATE TRIGGER i INSTEAD OF INSERT ON v \
                BEGIN INSERT INTO t(a) VALUES (new.a); END";
    let none = Renamed::default();
    for edit in HAND_EDITS {
        for only in [false, true] {
            let (new, notes) = edited_told(setup, edit, &["u"], plan, &none, only);
            assert!(new.is_empty(), "{edit}/{only}: {new:?}");
            assert_eq!(notes.len(), 1, "{edit}/{only}: {notes:?}");
            assert!(
                notes[0].starts_with("an update of `v` (setting `c`)")
                    && notes[0].ends_with("does not compile: no such table: main.gone2"),
                "{edit}/{only}: {notes:?}"
            );
            // The edit changes nothing of what the plan is told as: it is the
            // catalog the engine wrote.
            assert_eq!(
                (new, notes),
                told(setup, &[], plan, &none, only),
                "{edit}/{only}"
            );
        }
    }
    for only in [false, true] {
        let (new, _) = told(setup, &["u"], plan, &none, only);
        assert_eq!(new.len(), 1, "{only}: {new:?}");
    }
}

/// The issue's second case: the plan's own new trigger is the route into the old
/// break, and the plan is refused, with the heads edited or not. Negative: the
/// refusal is told once, for the write of the new name.
#[test]
fn the_issues_second_case_is_still_the_plans_beside_a_head_the_catalog_was_edited_to_hide() {
    let setup = "CREATE TABLE t(a); CREATE VIEW v AS SELECT * FROM t; \
                 CREATE TRIGGER dg INSTEAD OF DELETE ON v BEGIN DELETE FROM t; END; \
                 CREATE TRIGGER ig INSTEAD OF INSERT ON v BEGIN INSERT INTO gone VALUES (1); END";
    let plan = "ALTER TABLE t ADD COLUMN b; CREATE TRIGGER ub INSTEAD OF UPDATE OF b ON v \
                BEGIN INSERT INTO v(a) VALUES (1); END";
    let none = Renamed::default();
    for edit in HAND_EDITS {
        for only in [false, true] {
            let (new, notes) = edited_told(setup, edit, &["dg", "ig"], plan, &none, only);
            assert_eq!(new.len(), 1, "{edit}/{only}: {new:?}");
            assert!(
                new[0].starts_with("an update of `v` (setting `b`)")
                    && new[0].contains("after the plan, though it did not fail before it")
                    && new[0].ends_with("no such table: main.gone"),
                "{edit}/{only}: {new:?}"
            );
            assert_eq!(
                (new, notes),
                told(setup, &[], plan, &none, only),
                "{edit}/{only}"
            );
        }
    }
}

/// What a read head changes against an unread one, each on a catalog edited by
/// hand and compared with the same catalog the engine wrote (DEC-3427.1): a
/// healthy trigger beside a write nothing else serves is the view's own refusal,
/// so a plan that breaks that write is refused (it was a note); a write that the
/// trigger served is told when the plan cuts the trigger so that it no longer
/// serves it (it was silent). Negative: a plan that changes nothing of the view,
/// and one that adds a healthy trigger, say nothing.
#[test]
fn a_head_read_from_an_edited_catalog_answers_as_one_the_engine_wrote() {
    let none = Renamed::default();
    let broken = format!("CREATE TRIGGER g INSTEAD OF UPDATE ON v {BROKEN_BODY}");
    let base = "CREATE TABLE t(a, b); CREATE VIEW v AS SELECT a, b FROM t; ";
    let r = "CREATE TRIGGER r INSTEAD OF UPDATE OF a, b ON v BEGIN UPDATE t SET a = new.a; END";
    let cut = "DROP TRIGGER r; CREATE TRIGGER r INSTEAD OF UPDATE OF a ON v \
               BEGIN UPDATE t SET a = new.a; END";
    for edit in HAND_EDITS {
        for only in [false, true] {
            let said = edited_told(UNREAD_VIEW, edit, &["dg"], &broken, &none, only);
            assert_eq!(
                said,
                told(UNREAD_VIEW, &[], &broken, &none, only),
                "{edit}/{only}"
            );
            assert_eq!(said.0.len() + said.1.len(), 1, "{edit}/{only}: {said:?}");
            if only {
                // Where a trigger cannot be asked alone, the write is told.
                assert_eq!(said.0.len(), 1, "{edit}/{only}: {said:?}");
            }
            for quiet in [
                "CREATE TABLE z(x)",
                "CREATE TRIGGER g INSTEAD OF UPDATE ON v BEGIN DELETE FROM t; END",
            ] {
                assert_eq!(
                    edited_told(UNREAD_VIEW, edit, &["dg"], quiet, &none, only),
                    (vec![], vec![]),
                    "{edit}/{only}: {quiet}"
                );
            }
            let setup = format!("{base}{r}");
            let served = |edit: &str, names: &[&str]| {
                let (before, after) = edited_before_and_after(&setup, edit, names, cut, only);
                after.unserved(&before, &Renamed::default())
            };
            let told_cut = served(edit, &["r"]);
            assert_eq!(told_cut.len(), 1, "{edit}/{only}: {told_cut:?}");
            assert!(
                told_cut[0].contains("the plan changed the trigger `r`"),
                "{told_cut:?}"
            );
            assert_eq!(told_cut, served("CREATE TRIGGER", &[]), "{edit}/{only}");
        }
    }
}

/// The break through a trigger the plan makes again is told once beside an edited
/// head, as beside a head the engine wrote (D2 of DEC-3379.2 was told twice).
/// Negative: the same break through the unread head still is told twice.
#[test]
fn one_break_beside_an_edited_head_is_told_once() {
    let setup = format!("CREATE TABLE t(a); CREATE TRIGGER g AFTER UPDATE OF c ON t {BROKEN_BODY}");
    let plan = format!(
        "ALTER TABLE t ADD COLUMN c; DROP TRIGGER g; \
         CREATE TRIGGER g AFTER UPDATE OF c ON t {BROKEN_BODY}"
    );
    let none = Renamed::default();
    for edit in HAND_EDITS {
        let said = edited_told(&setup, edit, &["g"], &plan, &none, false);
        assert_eq!(said, told(&setup, &[], &plan, &none, false), "{edit}");
        names_one(&said.0, "g", "t", NO_TABLE);
        assert!(said.1.is_empty(), "{edit}: {said:?}");
    }
    let (new, notes) = told(&setup, &["g"], &plan, &none, false);
    assert_eq!((new.len(), notes.len()), (1, 1), "{new:?} {notes:?}");
}

/// What the head does not read stays what DEC-3379.1 and .2 say of an unread
/// one: a `TEMP` text in the main catalog is loaded and fired by the engine, but
/// the rehearsal replays stored text, which would make it a temporary trigger
/// that `DROP TRIGGER main.` cannot reach (measured: `no such trigger`), so it is
/// not read and asked as before. The issue's first case, with the heads edited so,
/// is told as with the mark of the unread tests above.
#[test]
fn a_temp_text_in_the_main_catalog_stays_unread_and_the_rehearsal_does_not_fail() {
    let setup = "CREATE TABLE t(a); CREATE VIEW v AS SELECT * FROM t; \
                 CREATE TRIGGER u INSTEAD OF UPDATE ON v BEGIN \
                 INSERT INTO v(a) VALUES (1); UPDATE gone2 SET x = 1; END";
    let plan = "ALTER TABLE t ADD COLUMN c; CREATE TRIGGER i INSTEAD OF INSERT ON v \
                BEGIN INSERT INTO t(a) VALUES (new.a); END";
    let none = Renamed::default();
    for edit in UNREAD_EDITS {
        for only in [false, true] {
            assert_eq!(
                edited_told(setup, edit, &["u"], plan, &none, only),
                told(setup, &["u"], plan, &none, only),
                "{edit}/{only}"
            );
        }
    }
    // Negative: two triggers of one view, both `TEMP`, are asked without an error.
    let two = "CREATE TABLE t(a); CREATE VIEW v AS SELECT * FROM t; \
               CREATE TRIGGER dg INSTEAD OF DELETE ON v BEGIN DELETE FROM t; END; \
               CREATE TRIGGER ig INSTEAD OF INSERT ON v BEGIN INSERT INTO gone VALUES (1); END";
    for edit in UNREAD_EDITS {
        let (before, _) =
            edited_before_and_after(two, edit, &["dg", "ig"], "CREATE TABLE z(x)", false);
        assert!(
            before.failing().len() <= 1,
            "{edit}: {:?}",
            before.failing()
        );
    }
}

#[test]
fn asking_only_what_compiles_reads_no_row_of_a_table_with_a_key() {
    let mut db = file(
        "CREATE TABLE p(x PRIMARY KEY); CREATE TABLE c(y REFERENCES p(x)); \
         CREATE TABLE d(a REFERENCES p(x))",
    );
    db.connection()
        .execute_batch("PRAGMA foreign_keys = OFF; INSERT INTO c VALUES (7)")
        .expect("an orphan");
    let copy = scratch(db.connection(), SCRATCH_LIMIT).expect("copied");
    FOREIGN_KEY_CHECKS.with(|count| count.set(0));
    let compiled = resolution_asking(&copy, Asks::Compiles).expect("asked");
    assert_eq!(FOREIGN_KEY_CHECKS.with(|count| count.get()), 0);
    assert_eq!(compiled.asked(), Asks::Compiles);
    assert!(compiled.is_empty(), "no orphan is asked of: {compiled:?}");
    // Negative: the whole resolution checks each table with a key, and finds
    // the orphan row.
    let whole = resolution(&copy).expect("asked");
    assert_eq!(FOREIGN_KEY_CHECKS.with(|count| count.get()), 2);
    assert_eq!(whole.asked(), Asks::CompilesAndOrphans);
    assert!(!whole.is_empty());
}

#[test]
fn a_write_that_stops_compiling_is_found_without_the_orphan_check() {
    // The key's parent column loses its unique index: the engine cannot
    // compile a write to the child (measured, DEC-3587.1), and that is still
    // asked when orphans are not.
    let mut db = file(
        "CREATE TABLE p(id INTEGER PRIMARY KEY, k); CREATE UNIQUE INDEX pk ON p(k); \
         CREATE TABLE c(y REFERENCES p(k))",
    );
    let copy = scratch(db.connection(), SCRATCH_LIMIT).expect("copied");
    let before = resolution_asking(&copy, Asks::Compiles).expect("asked");
    assert!(before.is_empty());
    copy.execute_batch("DROP INDEX pk").expect("dropped");
    let after = resolution_asking(&copy, Asks::Compiles).expect("asked");
    assert!(!after.new_since(&before, &Renamed::default()).is_empty());
    // Negative: the comparison asks what the first resolution asked, so it
    // reads no row either.
    FOREIGN_KEY_CHECKS.with(|count| count.set(0));
    let compared = compare(&copy, &before, &ChangeSet::default()).expect("compared");
    assert_eq!(FOREIGN_KEY_CHECKS.with(|count| count.get()), 0);
    assert!(
        compared
            .broken
            .iter()
            .any(|line| line.contains("an insert into `c` does not compile")),
        "{compared:?}"
    );
}

/// A default that fails on some evaluations and not on others (#3587, round 3).
const VOLATILE_DEFAULT: &str = "(abs(CASE WHEN random() > 0 THEN -9223372036854775808 ELSE 1 END))";

/// A default that fails on every evaluation made after a row was written on the
/// connection and on none before: the same question asked twice of an unchanged
/// schema, answered differently, without chance in it (#3598).
const FAILS_AFTER_A_WRITE: &str =
    "(CASE WHEN total_changes() > 0 THEN abs(-9223372036854775808) ELSE 1 END)";

/// The plan that writes the default of each `(table, column)`: a change of the
/// default, as the differ plans it.
fn written_defaults(of: &[(&str, &str)]) -> ChangeSet {
    use pbps_model::{Change, ColumnChange, ColumnRef, PlannedChange, TableName, Uid, UidKind};
    ChangeSet {
        changes: of
            .iter()
            .map(|(table, column)| {
                PlannedChange::new(Change::Column(ColumnChange::AlterColumnDefault {
                    uid: Uid::derived(UidKind::Column, &format!("{table}.{column}"), 0),
                    column: ColumnRef::new(TableName::new("main", *table), *column),
                    from: None,
                    to: Some("1".to_owned()),
                }))
            })
            .collect(),
    }
}

fn written_default(table: &str, column: &str) -> ChangeSet {
    written_defaults(&[(table, column)])
}

#[test]
fn what_compiles_is_the_same_on_every_asking_of_an_unchanged_schema() {
    let mut db = file(&format!(
        "CREATE TABLE d(a integer DEFAULT {VOLATILE_DEFAULT}); \
         CREATE VIEW v AS SELECT a FROM d"
    ));
    let copy = scratch(db.connection(), SCRATCH_LIMIT).expect("copied");
    let first = resolution_asking(&copy, Asks::Compiles).expect("asked");
    assert!(first.is_empty(), "{first:?}");
    for _ in 0..200 {
        let again = resolution_asking(&copy, Asks::Compiles).expect("asked");
        assert_eq!(again, first);
    }
    // The whole resolution compiles a default too (#3598), whatever asks it.
    for _ in 0..200 {
        assert_eq!(resolution(&copy).expect("asked").failing(), first.failing());
    }
    // Negative: a default the plan writes is evaluated, and answers differently
    // from one asking to the next (one in two fail; two hundred askings that all
    // agree would be a chance of 2^-199).
    let written = written_default("d", "a");
    let before = resolution(&copy).expect("asked");
    let answers: Vec<bool> = (0..200)
        .map(|_| {
            compare(&copy, &before, &written)
                .expect("compared")
                .broken
                .is_empty()
        })
        .collect();
    assert!(answers.contains(&true) && answers.contains(&false));
}

#[test]
fn compiles_runs_no_default_and_still_reports_one_that_does_not_compile() {
    let mut db = file(
        "CREATE TABLE fails(a DEFAULT (json('{'))); CREATE TABLE gone(a DEFAULT (nosuchfn()))",
    );
    let copy = scratch(db.connection(), SCRATCH_LIMIT).expect("copied");
    let compiled = resolution_asking(&copy, Asks::Compiles).expect("asked");
    let before = resolution(&copy).expect("asked");
    let whole = compare(&copy, &before, &written_defaults(&[("fails", "a")]))
        .expect("compared")
        .broken;
    // A default that compiles and fails when it is run is not asked of.
    let said_compiled = compiled.failing();
    let gone = said_compiled
        .iter()
        .find(|line| line.contains("gone.a") && line.contains("nosuchfn"))
        .expect("the default that does not compile");
    assert!(
        said_compiled.iter().all(|line| !line.contains("fails.a")),
        "{said_compiled:?}"
    );
    // Negative: a plan that writes it has it run, and is told so; what does not
    // compile is not told again (it failed before the plan, too).
    assert!(
        whole.iter().any(|line| line.contains("fails.a")),
        "{whole:?}"
    );
    assert!(
        whole.iter().all(|line| !line.contains("gone.a")),
        "{whole:?}"
    );
    // What does not compile has the same words once a plan writes it.
    let rewritten = compare(&copy, &before, &written_defaults(&[("gone", "a")])).expect("compared");
    assert!(
        rewritten.already.contains(gone) && rewritten.broken.is_empty(),
        "{rewritten:?}"
    );
}

#[test]
fn compiles_reports_a_view_that_does_not_resolve_in_the_words_of_the_whole_resolution() {
    let mut db = file("CREATE TABLE t(a); CREATE VIEW v AS SELECT a FROM t");
    let copy = scratch(db.connection(), SCRATCH_LIMIT).expect("copied");
    assert!(
        resolution_asking(&copy, Asks::Compiles)
            .expect("asked")
            .is_empty()
    );
    copy.execute_batch("DROP TABLE t").expect("dropped");
    let compiled = resolution_asking(&copy, Asks::Compiles).expect("asked");
    assert!(!compiled.is_empty());
    assert_eq!(
        compiled.failing(),
        resolution(&copy).expect("asked").failing()
    );
}

#[test]
fn only_a_default_the_plan_changes_is_evaluated_after_it() {
    let mut db = file(&format!(
        "CREATE TABLE d(id integer PRIMARY KEY, a integer DEFAULT {FAILS_AFTER_A_WRITE}); \
         CREATE TABLE o(id integer PRIMARY KEY)"
    ));
    let copy = scratch(db.connection(), SCRATCH_LIMIT).expect("copied");
    let before = resolution(&copy).expect("asked");
    assert!(before.is_empty(), "{before:?}");
    // The plan writes a row on the copy, and nothing of `d`'s default.
    copy.execute_batch("INSERT INTO o VALUES (1)")
        .expect("a row");
    let left = compare(&copy, &before, &written_default("o", "id")).expect("compared");
    assert!(left.broken.is_empty(), "{left:?}");
    assert!(
        compare(&copy, &before, &ChangeSet::default())
            .expect("compared")
            .broken
            .is_empty()
    );
    // Negative: the same copy and the same default, written by the plan, is
    // evaluated, and it fails on this copy.
    let written = compare(&copy, &before, &written_default("d", "a")).expect("compared");
    assert_eq!(
        written.broken,
        ["the default of `d.a` cannot be evaluated after the plan: integer overflow"]
    );
    // A written default is evaluated whatever the resolution asked of the keys:
    // the in-place verdict, which asks only what compiles, says the same words
    // (#3619), and a default the plan leaves is still not asked of.
    let compiling = resolution_asking(&copy, Asks::Compiles).expect("asked");
    let said = compare(&copy, &compiling, &written_default("d", "a")).expect("compared");
    assert_eq!(said.broken, written.broken);
    let left = compare(&copy, &compiling, &written_default("o", "id")).expect("compared");
    assert!(left.broken.is_empty(), "{left:?}");
}

#[test]
fn an_in_place_verdict_runs_exactly_the_defaults_the_plan_writes() {
    // 1,000 tables with 10 defaults each, asked as an in-place plan asks
    // (`Asks::Compiles` before and after): the statements that run a default
    // grow with the defaults the plan writes and not with the schema (#3619).
    let mut sql = String::new();
    for table in 0..1_000 {
        sql.push_str(&format!("CREATE TABLE t{table}(id integer PRIMARY KEY"));
        for column in 0..10 {
            sql.push_str(&format!(", c{column} integer DEFAULT {column}"));
        }
        sql.push_str(");");
    }
    let mut db = file(&sql);
    let copy = scratch(db.connection(), SCRATCH_LIMIT).expect("copied");
    let before = resolution_asking(&copy, Asks::Compiles).expect("asked");
    let counted = |plan: &ChangeSet| {
        DEFAULTS_COMPILED.with(|count| count.set(0));
        DEFAULTS_EVALUATED.with(|count| count.set(0));
        compare(&copy, &before, plan).expect("compared");
        (
            DEFAULTS_COMPILED.with(|count| count.get()),
            DEFAULTS_EVALUATED.with(|count| count.get()),
        )
    };
    // Negative: a plan that writes none runs none, over a schema full of them.
    assert_eq!(counted(&ChangeSet::default()), (10_000, 0));
    assert_eq!(counted(&written_default("t7", "c3")), (9_999, 1));
    assert_eq!(
        counted(&written_defaults(&[
            ("t7", "c3"),
            ("t8", "c4"),
            ("t9", "c5")
        ])),
        (9_997, 3)
    );
}

#[test]
fn a_written_default_that_fails_always_is_refused_and_an_unchanged_one_is_not() {
    let mut db = file(
        "CREATE TABLE fails(a DEFAULT (json('{'))); CREATE TABLE gone(a DEFAULT 1); \
         CREATE TABLE ok(a DEFAULT 1)",
    );
    let copy = scratch(db.connection(), SCRATCH_LIMIT).expect("copied");
    let before = resolution(&copy).expect("asked");
    assert!(
        before.is_empty(),
        "a compile is all the first question asks"
    );
    let unchanged = compare(&copy, &before, &written_default("ok", "a")).expect("compared");
    assert!(unchanged.broken.is_empty(), "{unchanged:?}");
    let written = compare(&copy, &before, &written_default("fails", "a")).expect("compared");
    assert_eq!(
        written.broken,
        ["the default of `fails.a` cannot be evaluated after the plan: malformed JSON"]
    );
    // Negative: the same default, left by the plan, is not asked of.
    let left = compare(&copy, &before, &written_default("ok", "a")).expect("compared");
    assert!(left.broken.is_empty());
    // And a default the plan writes that does not even compile is refused, as
    // it was: the words are the engine's, evaluated or compiled.
    copy.execute_batch("CREATE TABLE named(a DEFAULT (nosuchfn()))")
        .expect("a default that does not compile");
    let created = compare(&copy, &before, &written_default("named", "a")).expect("compared");
    assert!(
        created
            .broken
            .iter()
            .any(|line| line.contains("the default of `named.a`")
                && line.contains("no such function: nosuchfn")),
        "{created:?}"
    );
}

#[test]
fn the_defaults_a_plan_writes_are_read_from_its_typed_changes() {
    let from = declared_from(
        "CREATE TABLE d(a integer DEFAULT 1, n text); CREATE TABLE o(n text); \
         CREATE TABLE t(a integer DEFAULT 1)",
    );
    let to = declared_from(
        "CREATE TABLE d(a integer DEFAULT 2, n integer); \
         CREATE TABLE o(n text, z integer DEFAULT 7); \
         CREATE TABLE e(x integer DEFAULT 3, y integer); \
         CREATE TABLE u(b integer DEFAULT 1)",
    );
    let base_ids = ids(&from, &[]);
    let to_ids = ids(&to, &[("u", "t"), ("u.b", "t.a")]);
    let plan_of = |from: &Schema, base: &IdsFile, to: &Schema, declared: &IdsFile| {
        pbps_diff::diff(
            pbps_diff::Side {
                schema: from,
                ids: base,
            },
            pbps_diff::Side {
                schema: to,
                ids: declared,
            },
            &Sqlite::default(),
            &pbps_model::Hints::default(),
        )
        .expect("plans")
    };
    let plan = plan_of(&from, &base_ids, &to, &to_ids);
    let written = DefaultsWritten::of(&plan);
    let mut named: Vec<_> = written.columns.iter().cloned().collect();
    named.sort();
    // The default changed, the column added, a table created; the renamed
    // column keeps its default under its new names and is not written.
    assert_eq!(
        named,
        [("d", "a"), ("e", "x"), ("o", "z")].map(|(t, c)| (t.to_owned(), c.to_owned()))
    );
    // Negative: a retype beside an unchanged default, and a rename of both
    // names, write no default.
    let retyped = declared_from("CREATE TABLE d(a integer DEFAULT 1, n integer)");
    let kept = declared_from("CREATE TABLE d(a integer DEFAULT 1, n text)");
    let none = DefaultsWritten::of(&plan_of(
        &kept,
        &ids(&kept, &[]),
        &retyped,
        &ids(&retyped, &[]),
    ));
    assert_eq!(none, DefaultsWritten::default());
    let renamed_from = declared_from("CREATE TABLE t(a integer DEFAULT 1)");
    let renamed_to = declared_from("CREATE TABLE u(b integer DEFAULT 1)");
    let renamed = plan_of(
        &renamed_from,
        &ids(&renamed_from, &[]),
        &renamed_to,
        &ids(&renamed_to, &[("u", "t"), ("u.b", "t.a")]),
    );
    assert!(!renamed.changes.is_empty());
    assert_eq!(DefaultsWritten::of(&renamed), DefaultsWritten::default());
    // A default written beside a rename is named by the names the plan leaves.
    let both = declared_from("CREATE TABLE u(b integer DEFAULT 5)");
    let renamed_and_changed = plan_of(
        &renamed_from,
        &ids(&renamed_from, &[]),
        &both,
        &ids(&both, &[("u", "t"), ("u.b", "t.a")]),
    );
    assert!(DefaultsWritten::of(&renamed_and_changed).has("U", "B"));
    assert!(!DefaultsWritten::of(&renamed_and_changed).has("t", "a"));
}

#[test]
fn a_default_the_plan_leaves_costs_one_prepare_and_one_the_plan_writes_one_step() {
    // 1,000 tables with 10 defaults each, the count of statements asked for
    // the defaults, before the plan and after it (#3598).
    let mut sql = String::new();
    for table in 0..1_000 {
        sql.push_str(&format!("CREATE TABLE t{table}(id integer PRIMARY KEY"));
        for column in 0..10 {
            sql.push_str(&format!(", c{column} integer DEFAULT {column}"));
        }
        sql.push_str(");");
    }
    let mut db = file(&sql);
    let copy = scratch(db.connection(), SCRATCH_LIMIT).expect("copied");
    let counted = |ask: &dyn Fn()| {
        DEFAULTS_COMPILED.with(|count| count.set(0));
        DEFAULTS_EVALUATED.with(|count| count.set(0));
        ask();
        (
            DEFAULTS_COMPILED.with(|count| count.get()),
            DEFAULTS_EVALUATED.with(|count| count.get()),
        )
    };
    let before = resolution(&copy).expect("asked");
    let first = counted(&|| {
        resolution(&copy).expect("asked");
    });
    let untouched = counted(&|| {
        compare(&copy, &before, &ChangeSet::default()).expect("compared");
    });
    let one = counted(&|| {
        compare(&copy, &before, &written_default("t7", "c3")).expect("compared");
    });
    let all = counted(&|| {
        compare(
            &copy,
            &before,
            &written_defaults(&[("t7", "c3"), ("t8", "c4")]),
        )
        .expect("compared");
    });
    eprintln!(
        "statements for 1,000 tables x 10 defaults (compiled, evaluated): before the plan {first:?}, after a plan that writes none {untouched:?}, one {one:?}, two {all:?}"
    );
    assert_eq!(first, (10_000, 0));
    assert_eq!(untouched, (10_000, 0));
    // Negative: a written default is stepped instead of prepared, not as well.
    assert_eq!(one, (9_999, 1));
    assert_eq!(all, (9_998, 2));
}

/// Hand-built changes for the reading of what a plan writes: each carries the
/// names the differ gives it, which are the declared (final) ones.
mod written_by_hand {
    use super::*;
    use pbps_model::{
        Change, ColumnChange, ColumnRef, PlannedChange, Table, TableChange, TableName, Uid, UidKind,
    };

    fn uid(key: &str) -> Uid {
        Uid::derived(UidKind::Column, key, 0)
    }

    fn table_name(name: &str) -> TableName {
        TableName::new("main", name)
    }

    fn with_default(default: &str) -> Box<pbps_model::Column> {
        let mut column = pbps_model::Column::new(pbps_model::ColumnType::simple("integer"));
        column.value_source = pbps_model::ValueSource::Default(default.to_owned());
        Box::new(column)
    }

    fn plan(changes: Vec<Change>) -> ChangeSet {
        ChangeSet {
            changes: changes.into_iter().map(PlannedChange::new).collect(),
        }
    }

    fn rename_column(table: &str, from: &str, to: &str) -> Change {
        Change::Column(ColumnChange::RenameColumn {
            uid: uid(&format!("{table}.{from}")),
            table: table_name(table),
            from: from.into(),
            to: to.into(),
            table_was: None,
        })
    }

    fn add_column(table: &str, name: &str, default: &str) -> Change {
        Change::Column(ColumnChange::AddColumn {
            uid: uid(&format!("{table}.{name}.new")),
            table: table_name(table),
            name: name.into(),
            column: with_default(default),
        })
    }

    fn rebuild(name: &str) -> Change {
        Change::Table(TableChange::RebuildTable {
            uid: uid(name),
            name: table_name(name),
            before: Box::new(Table::default()),
            after: Box::new(Table::default()),
            layout: Box::default(),
            statistics: false,
            max_rows: 0,
            rowid: Default::default(),
            restated: Vec::new(),
        })
    }

    fn alter_default(table: &str, column: &str, to: Option<&str>) -> Change {
        Change::Column(ColumnChange::AlterColumnDefault {
            uid: uid(&format!("{table}.{column}")),
            column: ColumnRef::new(table_name(table), column),
            from: Some("1".to_owned()),
            to: to.map(str::to_owned),
        })
    }

    #[test]
    fn a_name_a_rename_gave_up_and_a_new_column_took_is_the_new_columns() {
        // `a` renamed to `b`, and a new `a` with a default: the default written
        // is the new `a`'s, and the renamed column's kept default is not.
        let written = DefaultsWritten::of(&plan(vec![
            rename_column("t", "a", "b"),
            add_column("t", "a", "(json('{'))"),
        ]));
        assert!(written.has("t", "a"));
        assert!(!written.has("t", "b"), "{written:?}");
        // The table's twin: `t` renamed to `u`, and a new table `t` that holds
        // a default.
        let mut created = Table::default();
        created
            .columns
            .insert("x".into(), *with_default("(json('{'))"));
        let written = DefaultsWritten::of(&plan(vec![
            Change::Table(TableChange::RenameTable {
                uid: uid("t"),
                from: table_name("t"),
                to: table_name("u"),
                defaults: Vec::new(),
            }),
            Change::Table(TableChange::CreateTable {
                uid: uid("t.new"),
                name: table_name("t"),
                table: Box::new(created),
                beside_default: None,
                moves_at_most: None,
            }),
        ]));
        assert!(written.has("T", "X"));
        assert!(!written.has("u", "x"), "{written:?}");
        // Negative: the names are not folded to the old ones.
        assert!(!DefaultsWritten::of(&plan(vec![rename_column("t", "a", "b")])).has("t", "b"));
    }

    #[test]
    fn a_default_altered_beside_a_rename_is_named_by_the_final_name() {
        // The differ gives the alteration the declared name of the column.
        let written = DefaultsWritten::of(&plan(vec![
            rename_column("t", "a", "b"),
            alter_default("t", "b", Some("2")),
        ]));
        assert!(written.has("t", "b"));
        assert!(!written.has("t", "a"));
        // Negative: a default given up writes none.
        assert_eq!(
            DefaultsWritten::of(&plan(vec![alter_default("t", "b", None)])),
            DefaultsWritten::default()
        );
    }

    #[test]
    fn a_rebuilds_default_is_written_only_by_the_part_that_changes_it() {
        // The rebuild is one entry of the plan and its parts are entries beside
        // it: the rebuild alone names no default.
        assert_eq!(
            DefaultsWritten::of(&plan(vec![rebuild("t")])),
            DefaultsWritten::default()
        );
        let written = DefaultsWritten::of(&plan(vec![
            rebuild("t"),
            alter_default("t", "a", Some("2")),
        ]));
        assert!(written.has("t", "a"));
        assert_eq!(written.columns.len(), 1);
    }
}
