//! What a rebuild could not restate, asked of real SQLite databases.

use pbps_db::sqlite::{Connection, OpenMode};
use pbps_dialect::{NewKey, RebuildCheck};
use pbps_model::TableName;

use super::{Object, Reason, Unrestatable, precheck, unrestatable};
use crate::catalog::text::qualifies;
use crate::tests::{Fresh, refusal};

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
        indexes: Vec::new(),
        key_changes: false,
        new_key: None,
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
    let mut listed = mark();
    listed.indexes = vec!["Extra".into()];
    assert_eq!(checked(&sql, &listed), Ok(()));
    let own = "CREATE TABLE t(a integer, b text, UNIQUE (b))";
    assert_eq!(checked(own, &mark()), Ok(()));
}

#[test]
fn a_changing_key_that_another_table_references_without_a_column_is_refused() {
    let table = "CREATE TABLE t(a integer PRIMARY KEY, b text)";
    let implicit = [table, "; CREATE TABLE c(p REFERENCES T)"].concat();
    let named = [table, "; CREATE TABLE c(p REFERENCES t(a))"].concat();
    let mut changes = mark();
    changes.key_changes = true;
    lost(&implicit, &changes, "`c`");
    // Negative: a named column stays what it is, and a key that stays moves
    // nothing.
    assert_eq!(checked(&named, &changes), Ok(()));
    assert_eq!(checked(&implicit, &mark()), Ok(()));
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
