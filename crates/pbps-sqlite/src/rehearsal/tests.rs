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

use super::{
    About, Compared, Detail, Renamed, Resolution, SCRATCH_LIMIT, Unresolved, compare, explain_copy,
    resolution, scratch, scratch_within,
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
    let new = after.new_since(&before, &Renamed::default());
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
    assert_eq!(unknown.len(), before.0.len(), "{unknown:?}");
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
    assert_eq!(before.0.len(), 1);
    assert_eq!(before.0[0].name, "c(y) -> p(x)");
}

#[test]
fn a_key_that_could_not_be_checked_before_a_rename_is_not_the_plans_after_it() {
    // The child references a column that is no key, so its keys cannot be
    // checked; the engine's sentence quotes the parent's name.
    let mut db = file("CREATE TABLE p(x, w); CREATE TABLE c(y REFERENCES p(w))");
    let copy = scratch(db.connection(), SCRATCH_LIMIT).expect("copied");
    let before = resolution(&copy).expect("asked");
    let was = before.failing();
    assert_eq!(was.len(), 1, "{was:?}");
    copy.execute_batch("ALTER TABLE p RENAME TO p2")
        .expect("the rename");
    let after = resolution(&copy).expect("asked");
    let now = after.failing();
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

/// Of a view with a trigger whose head is not read, no write is guessed: what no
/// read head names is unknown, and no finding.
#[test]
fn a_view_trigger_whose_head_is_not_read_asks_no_write_on_a_guess() {
    let mut db = file(
        "CREATE TABLE t(a); CREATE VIEW v AS SELECT a FROM t; \
         CREATE TRIGGER g INSTEAD OF UPDATE ON v BEGIN INSERT INTO t VALUES (1); END",
    );
    // A text the engine loads and the reader does not: `IF NOT EXISTS`, which
    // the engine never stores itself.
    db.connection()
        .execute_batch(
            "PRAGMA writable_schema = ON; \
             UPDATE sqlite_schema SET sql = replace(sql, 'TRIGGER g', 'TRIGGER IF NOT EXISTS g') \
             WHERE name = 'g'; \
             PRAGMA writable_schema = RESET",
        )
        .expect("rewritten");
    db.reopen();
    let c = db.connection();
    c.execute_batch("EXPLAIN UPDATE v SET a = 1")
        .expect("the engine still has the trigger");
    let found = resolution(c).expect("asked");
    assert!(found.failing().is_empty(), "{:?}", found.failing());
    // It is unknown as a trigger, whatever write it is for.
    assert!(
        found.0.iter().any(|item| item.what == "trigger"
            && item.name == "g"
            && item.detail == Detail::Unknown),
        "{found:?}"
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
    let new = after.new_since(&before, &Renamed::default());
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
    assert_eq!(before.failing().len(), 1, "{:?}", before.failing());
    assert!(!before.is_empty());
    copy.execute_batch(
        "PRAGMA foreign_keys = OFF; CREATE TABLE c_new(a, b REFERENCES q(x)); \
         INSERT INTO c_new SELECT a, b FROM c; DROP TABLE c; \
         ALTER TABLE c_new RENAME TO c; INSERT INTO d VALUES (9); PRAGMA foreign_keys = ON",
    )
    .expect("the uncheckable key is gone, and another table gains an orphan");
    let after = resolution(&copy).expect("asked");
    let new = after.new_since(&before, &Renamed::default());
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
        Resolution(vec![Unresolved {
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
    let lines = resolution(&copy)
        .expect("asked")
        .new_since(&before, &Renamed::default());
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
        let said = |compared: &Compared, expected: Option<&str>| match expected {
            Some(expected) => compared.broken.len() == 1 && compared.broken[0].contains(expected),
            None => compared.broken.is_empty(),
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
                found.0.iter().all(|u| u.what != "update list of trigger"),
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
    let parts: usize = before.0.iter().map(|item| item.about.len()).sum();
    assert!(parts > 0, "{before:?}");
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
        assert!(resolved.0.is_empty(), "{setup}: {resolved:?}");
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
        let before = Resolution(vec![said(was, answer)]);
        let after = Resolution(vec![said(&now, failed())]);
        let found = (
            after.new_since(&before, &renamed).len(),
            after.not_compared(&before, &renamed).len(),
        );
        assert_eq!(found, (new, apart), "{before:?} {after:?}");
    }
    // An unknown about a thing stands whatever else was said of it.
    for answers in [[failed(), Detail::Unknown], [Detail::Unknown, failed()]] {
        let before = Resolution(answers.map(|detail| said(&whole, detail)).to_vec());
        let after = Resolution(vec![said(&[table("p2"), trigger("g")], failed())]);
        assert_eq!(after.not_compared(&before, &renamed).len(), 1, "{before:?}");
        assert!(after.new_since(&before, &renamed).is_empty(), "{before:?}");
    }
    // Nothing shorter than an unknown lies under it.
    let before = Resolution(vec![said(&one, Detail::Unknown)]);
    let after = Resolution(vec![said(&[table("p2"), trigger("g")], failed())]);
    assert_eq!(after.new_since(&before, &renamed).len(), 1);
    // Of two answers about the same things the first is the earlier one.
    let before = Resolution(vec![
        said(&whole, Detail::Rows(1)),
        said(&whole, Detail::Rows(5)),
    ]);
    let after = Resolution(vec![said(&[table("p2"), trigger("g")], Detail::Rows(3))]);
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
        let parts: usize = before.0.iter().map(|item| item.about.len()).sum();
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
            before.0.iter().any(|item| item.about.len() == 66),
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
    let before = Resolution(vec![
        said("g", None, Detail::Unknown),
        said("h", Some("x"), Detail::Unknown),
    ]);
    let after = Resolution(vec![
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
    assert!(
        found.0.iter().any(|item| item.what == "trigger"
            && item.name == "bv_old"
            && item.detail == Detail::Unknown),
        "{found:?}"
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

fn statements() -> usize {
    super::TRIGGER_STATEMENTS.with(std::cell::Cell::get)
}

/// A database with no broken trigger costs a statement for each kind of write
/// its triggers answer to, and none is asked alone.
#[test]
fn a_database_without_a_broken_trigger_asks_no_trigger_alone() {
    let mut db = file(&format!(
        "{TWO}CREATE TRIGGER i AFTER INSERT ON t BEGIN INSERT INTO h VALUES (1); END; \
         CREATE TRIGGER d AFTER DELETE ON t BEGIN INSERT INTO h VALUES (1); END; \
         CREATE TRIGGER u AFTER UPDATE OF a ON t BEGIN INSERT INTO h VALUES (1); END"
    ));
    let start = statements();
    let found = resolution(db.connection()).expect("asked");
    assert!(found.is_empty());
    assert_eq!(
        statements() - start,
        3,
        "insert, delete, update of the columns"
    );
    // A trigger that lists a rowid name asks one statement more, once.
    db.connection()
        .execute_batch(
            "CREATE TRIGGER r1 AFTER UPDATE OF rowid ON t BEGIN INSERT INTO h VALUES (1); END; \
             CREATE TRIGGER r2 AFTER UPDATE OF oid ON t BEGIN INSERT INTO h VALUES (1); END",
        )
        .expect("made");
    let start = statements();
    resolution(db.connection()).expect("asked");
    assert_eq!(statements() - start, 4);
    // Negative: a table with no trigger asks nothing.
    let mut bare = file("CREATE TABLE t(a)");
    let start = statements();
    resolution(bare.connection()).expect("asked");
    assert_eq!(statements(), start);
}

/// A group that fails is asked trigger by trigger: a savepoint, the group's
/// triggers dropped, the write asked with all of them gone (what is left is not
/// theirs), then each made, asked and dropped, and the rollback: four a trigger
/// and three, and the one that said the group fails. Triggers found clean beside
/// a failing sibling their statement fires directly are not asked again.
#[test]
fn a_failing_group_costs_four_statements_a_trigger_and_four() {
    for n in [1usize, 3, 6] {
        let mut setup = String::from("CREATE TABLE t(a); CREATE TABLE h(n); ");
        for i in 0..n {
            let table = if i == 0 { "gone" } else { "h" };
            setup.push_str(&format!(
                "CREATE TRIGGER g{i} AFTER INSERT ON t BEGIN INSERT INTO {table} VALUES ({i}); END; "
            ));
        }
        let mut db = file(&setup);
        let start = statements();
        let found = resolution(db.connection()).expect("asked");
        assert_eq!(statements() - start, 1 + 4 * n + 3, "{n} triggers");
        assert_eq!(found.failing().len(), 1, "{:?}", found.failing());
    }
}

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

/// A connection that may not write (the apply's, which only asks, DEC-2950.25)
/// cannot ask a trigger alone, and must not try: a failing group is the write's
/// finding, naming no trigger, and nothing is changed.
#[test]
fn a_connection_that_may_not_write_keys_a_failing_group_by_its_write_and_changes_nothing() {
    let mut db = file(&format!("{TWO}{OLD_UPDATE}{OTHER_UPDATE}"));
    let c = db.connection();
    c.execute_batch("PRAGMA query_only = ON")
        .expect("read only");
    let found = resolution(c).expect("asked");
    let lines = found.failing();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(
        lines[0].contains("an update of `t` does not compile")
            && lines[0].contains("may not ask them alone"),
        "{lines:?}"
    );
    assert!(
        found.0.iter().all(|item| item.what != "trigger"),
        "{found:?}"
    );
    assert_eq!(
        count(
            c,
            "SELECT count(*) FROM sqlite_schema WHERE type = 'trigger'"
        ),
        2
    );
    // Negative: where the group is clean nothing is charged, writing or not.
    let mut clean = file(&format!("{TWO}{OTHER_UPDATE}"));
    clean
        .connection()
        .execute_batch("PRAGMA query_only = ON")
        .expect("read only");
    assert!(resolution(clean.connection()).expect("asked").is_empty());
}

// PR #3369, round 1: the findings, reproduced. Each of these fails on the
// head `88ee89652`; they are the specification of the fix, not part of it.

/// What the engine says of one statement, run on the database as it is.
fn engine_says(db: &mut Fresh, sql: &str) -> Option<String> {
    db.connection().query(sql, &[]).err().map(|e| e.to_string())
}

/// Finding 1. The statement of a new trigger `UPDATE OF a` fires, through its
/// body, an old trigger `UPDATE OF b` that was never going to fire for `a`:
/// isolation drops that sibling, so the new trigger compiles alone and the break
/// that goes through the sibling is not seen.
#[test]
fn a_new_trigger_whose_body_fires_an_old_broken_sibling_is_the_plans_break() {
    let setup = "CREATE TABLE t(a, b); \
                 CREATE TRIGGER old AFTER UPDATE OF b ON t BEGIN INSERT INTO gone VALUES (1); END";
    let change = "CREATE TRIGGER fresh AFTER UPDATE OF a ON t BEGIN UPDATE t SET b = 1; END";
    let write = "EXPLAIN UPDATE main.t SET a = a";
    let mut db = file(setup);
    assert_eq!(engine_says(&mut db, write), None, "worked before the plan");
    let before = resolution(db.connection()).expect("before");
    db.connection().execute_batch(change).expect("the plan");
    assert!(
        engine_says(&mut db, write).is_some_and(|said| said.contains("gone")),
        "fails after the plan, through `old`"
    );
    let new = resolution(db.connection())
        .expect("after")
        .new_since(&before, &Renamed::default());
    assert!(
        new.iter().any(|line| line.contains("fresh")),
        "the new trigger is blamed, as the nested limit blames the trigger whose write fails: {new:?}"
    );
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

/// Control for finding 1 (passes on `88ee89652`, and on master): where the old
/// broken trigger is of **another event**, isolation does not drop it, so a new
/// trigger whose body fires it is blamed. Only a sibling of the same event is
/// dropped, and only that one hides.
#[test]
fn a_new_trigger_whose_body_fires_an_old_broken_trigger_of_another_event_is_the_plans_break() {
    let setup = "CREATE TABLE t(a, b); \
                 CREATE TRIGGER old AFTER INSERT ON t BEGIN INSERT INTO gone VALUES (1); END";
    let change =
        "CREATE TRIGGER fresh AFTER UPDATE OF a ON t BEGIN INSERT INTO t VALUES (1, 2); END";
    let new = asked(setup, change).0;
    assert!(new.iter().any(|line| line.contains("fresh")), "{new:?}");
}

// PR #3369, round 1: what the fixes add.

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

/// Finding 3: a group broken before the plan is old whatever else joins it, so
/// a healthy trigger added beside the broken one is not the plan's; and a group
/// the plan breaks is, still, on this path.
#[test]
fn a_read_only_group_that_failed_before_is_old_and_one_the_plan_breaks_is_new() {
    let setup =
        format!("{TWO}CREATE TRIGGER old AFTER INSERT ON t BEGIN INSERT INTO gone VALUES (1); END");
    let healthy = "CREATE TRIGGER fresh AFTER INSERT ON t BEGIN INSERT INTO h VALUES (1); END";
    assert_eq!(asked_read_only(&setup, healthy), Vec::<String>::new());
    // Negative: the group was clean and the plan breaks it.
    let new = asked_read_only(
        TWO,
        "CREATE TRIGGER fresh AFTER INSERT ON t BEGIN INSERT INTO gone VALUES (1); END",
    );
    assert_eq!(new.len(), 1, "{new:?}");
    assert!(
        new[0].contains("an insert into `t` does not compile"),
        "{new:?}"
    );
}

/// Finding 1, the directly fired sibling: both list `a`, so the new trigger's own
/// statement fires the old one, and the write fails for the old one's reason.
#[test]
fn a_new_healthy_trigger_is_not_blamed_for_a_broken_sibling_its_statement_fires() {
    for (list, name) in [("OF a", "listing the same name"), ("", "with no list")] {
        let setup = format!(
            "CREATE TABLE t(a, b); CREATE TABLE h(n); \
             CREATE TRIGGER old AFTER UPDATE {list} ON t BEGIN INSERT INTO gone VALUES (1); END"
        );
        let change =
            "CREATE TRIGGER fresh AFTER UPDATE OF a ON t BEGIN INSERT INTO h VALUES (1); END";
        let (new, not_compared) = asked(&setup, change);
        assert!(new.is_empty() && not_compared.is_empty(), "{name}: {new:?}");
    }
    // Negative: one that lists another name is not fired, and a healthy new
    // trigger beside it is as clean as it was.
    let setup = "CREATE TABLE t(a, b); CREATE TABLE h(n); \
                 CREATE TRIGGER old AFTER UPDATE OF b ON t BEGIN INSERT INTO gone VALUES (1); END";
    let change = "CREATE TRIGGER fresh AFTER UPDATE OF a ON t BEGIN INSERT INTO h VALUES (1); END";
    assert!(asked(setup, change).0.is_empty());
}

/// Finding 1, an unread head counts as firing directly: it may fire for any
/// write, so a failing write proves nothing about the new trigger.
#[test]
fn an_unread_sibling_counts_as_firing_directly() {
    let mut db = file(&format!(
        "{TWO}CREATE TRIGGER old AFTER UPDATE OF a ON t BEGIN INSERT INTO gone VALUES (1); END"
    ));
    // A text the engine loads and the reader does not: `IF NOT EXISTS`.
    db.connection()
        .execute_batch(
            "PRAGMA writable_schema = ON; \
             UPDATE sqlite_schema SET sql = replace(sql, 'TRIGGER old', 'TRIGGER IF NOT EXISTS old') \
             WHERE name = 'old'; PRAGMA writable_schema = RESET",
        )
        .expect("rewritten");
    db.reopen();
    let c = db.connection();
    let before = resolution(c).expect("before");
    c.execute_batch(
        "CREATE TRIGGER fresh AFTER UPDATE OF a ON t BEGIN INSERT INTO h VALUES (1); END",
    )
    .expect("the plan");
    let new = resolution(c)
        .expect("after")
        .new_since(&before, &Renamed::default());
    assert!(new.is_empty(), "{new:?}");
    // Negative: the same body that does not compile is the new trigger's.
    c.execute_batch("DROP TRIGGER fresh; CREATE TRIGGER fresh AFTER UPDATE OF a ON t BEGIN INSERT INTO gone VALUES (1); END")
        .expect("broken");
    let new = resolution(c)
        .expect("after")
        .new_since(&before, &Renamed::default());
    assert!(new.iter().any(|line| line.contains("fresh")), "{new:?}");
}

/// Finding 2, the other actions: `ON UPDATE CASCADE` reaches a child's update
/// trigger through the key column; `SET NULL` reaches it from a delete.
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
        ("", "ON UPDATE CASCADE", "UPDATE", "an update of `p`"),
        ("", "ON DELETE SET NULL", "UPDATE", "a delete from `p`"),
        ("", "ON DELETE CASCADE", "DELETE", "a delete from `p`"),
    ] {
        let setup = format!("{parent}{}", child(before_action, event));
        let new = asked(&setup, &remake(after_action, event)).0;
        assert_eq!(new.len(), 1, "{after_action}: {new:?}");
        assert!(
            new[0].contains(write) && new[0].contains("foreign-key action"),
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

/// Finding 2: the probe's own statement is no refusal. A parent with no rowid, a
/// key that is a generated column, a key to a table that is not there, and a key
/// that names the primary key by omission, all resolve clean.
#[test]
fn the_cascade_probe_makes_no_refusal_of_its_own() {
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
        format!("CREATE TABLE c(p REFERENCES nowhere(id) {actions})"),
        format!(
            "CREATE TABLE p(id integer PRIMARY KEY, v); CREATE TABLE \"C d\"(p REFERENCES p(id) {actions})"
        ),
    ] {
        let mut db = file(&format!("PRAGMA foreign_keys = ON; {setup}"));
        let found = resolution(db.connection()).expect("asked");
        assert!(
            found.0.iter().all(|item| item.what != "write"),
            "{setup}: {:?}",
            found.failing()
        );
    }
    // Negative: with a broken child trigger the delete is still reported on the
    // generated-key parent, and the update, which has no key to set, is not.
    let mut db = file(&format!(
        "PRAGMA foreign_keys = ON; CREATE TABLE p(a, k AS (a + 1) STORED UNIQUE); \
         CREATE TABLE c(p REFERENCES p(k) {actions}); \
         CREATE TRIGGER cd AFTER DELETE ON c BEGIN INSERT INTO gone VALUES (1); END"
    ));
    let found = resolution(db.connection()).expect("asked");
    let writes: Vec<_> = found.0.iter().filter(|item| item.what == "write").collect();
    assert_eq!(writes.len(), 1, "{found:?}");
    assert!(
        writes[0].about.contains(&About::Write("delete")),
        "{writes:?}"
    );
}

/// Finding 2: a write that the parent's own triggers already fail is told by
/// them, and not a second time; and a healthy trigger of the parent is not blamed
/// for a failure that comes from the child.
#[test]
fn a_cascade_failure_is_not_told_twice_and_blames_no_healthy_parent_trigger() {
    let cascade = "PRAGMA foreign_keys = ON; CREATE TABLE p(id integer PRIMARY KEY); CREATE TABLE h(n); \
                   CREATE TABLE c(p REFERENCES p(id) ON DELETE CASCADE); \
                   CREATE TRIGGER cd AFTER DELETE ON c BEGIN INSERT INTO gone VALUES (1); END; ";
    // The parent's own delete trigger is healthy: the write is the finding.
    let mut db = file(&format!(
        "{cascade}CREATE TRIGGER pd AFTER DELETE ON p BEGIN INSERT INTO h VALUES (1); END"
    ));
    let found = resolution(db.connection()).expect("asked");
    let lines = found.failing();
    assert!(
        lines.iter().any(|line| line.contains("a delete from `p`")),
        "{lines:?}"
    );
    assert_eq!(
        found.0.iter().filter(|item| item.what == "write").count(),
        1,
        "told once: {found:?}"
    );
    assert!(
        found
            .0
            .iter()
            .all(|item| !(item.what == "trigger" && item.name == "pd")),
        "a trigger that compiles with its siblings gone is not at fault: {found:?}"
    );
    // Negative: its own delete trigger is broken and nothing cascades into a
    // broken child: one finding, the trigger's.
    let mut db = file(
        "CREATE TABLE p(id integer PRIMARY KEY); CREATE TABLE h(n); \
         CREATE TRIGGER pd AFTER DELETE ON p BEGIN INSERT INTO gone VALUES (1); END",
    );
    let found = resolution(db.connection()).expect("asked");
    assert!(
        found.0.len() == 1 && found.0[0].what == "trigger" && found.0[0].name == "pd",
        "{found:?}"
    );
    // The limit: with both, the write is told and the parent's own trigger is not
    // named, since a write that fails with its triggers gone proves nothing of them.
    let mut db = file(&format!(
        "{cascade}CREATE TRIGGER pd AFTER DELETE ON p BEGIN INSERT INTO gone VALUES (1); END"
    ));
    let found = resolution(db.connection()).expect("asked");
    assert!(
        found
            .0
            .iter()
            .all(|item| !(item.what == "trigger" && item.name == "pd")),
        "{found:?}"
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

/// Finding 5: a table with many triggers without a list builds its all-column
/// update once, as the previous rehearsal did, and not once for each.
#[test]
fn the_all_column_update_is_built_once_for_a_table_however_many_triggers_it_has() {
    let mut setup = String::from("CREATE TABLE t(a, b, c); CREATE TABLE h(n); ");
    for i in 0..8 {
        setup.push_str(&format!(
            "CREATE TRIGGER u{i} AFTER UPDATE ON t BEGIN INSERT INTO h VALUES ({i}); END; "
        ));
    }
    let mut db = file(&setup);
    let start = super::EVERY_BUILDS.with(std::cell::Cell::get);
    resolution(db.connection()).expect("asked");
    assert_eq!(super::EVERY_BUILDS.with(std::cell::Cell::get) - start, 1);
    // Negative: a failing group builds it once more, for the write asked with its
    // triggers gone, and not once for each trigger: each one's own statement sets
    // one column.
    db.connection()
        .execute_batch(
            "CREATE TRIGGER bad AFTER UPDATE ON t BEGIN INSERT INTO gone VALUES (1); END",
        )
        .expect("one more");
    let start = super::EVERY_BUILDS.with(std::cell::Cell::get);
    resolution(db.connection()).expect("asked");
    assert_eq!(super::EVERY_BUILDS.with(std::cell::Cell::get) - start, 2);
}
