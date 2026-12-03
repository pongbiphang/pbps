//! What a rebuild could not restate, asked of real SQLite databases.

use pbps_db::sqlite::{Connection, OpenMode};
use pbps_dialect::{NewKey, RebuildCheck, UniqueRule};
use pbps_model::{ForeignKey, ObjectLocalName, ReferentialAction, TableName};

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
        foreign_keys: Vec::new(),
        unique_rules: Vec::new(),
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

/// A mark for `t(a, b)` whose statements declare `keys`, in that order.
fn keyed(keys: Vec<(ObjectLocalName, ForeignKey)>) -> RebuildCheck {
    RebuildCheck {
        foreign_keys: keys,
        ..mark()
    }
}

/// What the precheck of `t` relies on: SQLite takes the keys to one parent in
/// the order of a child's text, and the child tables last made first. A library
/// that changes either fails here.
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
}

#[test]
fn two_keys_of_the_table_that_would_be_declared_the_other_way_round_are_refused() {
    use ReferentialAction::{Cascade, NoAction, Restrict, SetNull};
    // The file declares the key on `a` first; the plan the key on `b`.
    let stored = |first: &str, second: &str, rest: &str| {
        format!(
            "CREATE TABLE p(id INTEGER PRIMARY KEY); CREATE TABLE t(a integer, b text, \
             FOREIGN KEY (a) REFERENCES p(id) {first}, \
             FOREIGN KEY (b) REFERENCES p(id) {second}){rest}"
        )
    };
    let swapped = |first: (ReferentialAction, ReferentialAction),
                   second: (ReferentialAction, ReferentialAction)| {
        keyed(vec![
            written("by_b", &["b"], "p", &["id"], second.0, second.1),
            written("on_a", &["a"], "p", &["id"], first.0, first.1),
        ])
    };
    let named = "name them so that `on_a` sorts before `by_b`";
    let cascade = "ON DELETE CASCADE";
    let restrict = "ON DELETE RESTRICT";
    let refused = swapped((Cascade, NoAction), (Restrict, NoAction));
    lost(&stored(cascade, restrict, ""), &refused, named);
    lost(
        &stored("ON UPDATE CASCADE", "ON UPDATE SET NULL", ""),
        &swapped((NoAction, Cascade), (NoAction, SetNull)),
        named,
    );
    // The same action twice, with nothing following the table: its own
    // constraints and rows can see the state between the two.
    let nulls = "ON DELETE SET NULL";
    let same = swapped((SetNull, NoAction), (SetNull, NoAction));
    lost(&stored(nulls, nulls, ""), &same, named);
    let cascades = swapped((Cascade, NoAction), (Cascade, NoAction));
    lost(&stored(cascade, cascade, ""), &cascades, named);
    // The order the file already has.
    let kept = keyed(vec![
        written("on_a", &["a"], "p", &["id"], Cascade, NoAction),
        written("by_b", &["b"], "p", &["id"], Restrict, NoAction),
    ]);
    assert_eq!(checked(&stored(cascade, restrict, ""), &kept), Ok(()));
    // A key that acts on nothing, and two that only refuse.
    let idle = swapped((Cascade, NoAction), (NoAction, NoAction));
    assert_eq!(checked(&stored(cascade, "", ""), &idle), Ok(()));
    let idle_first = swapped((NoAction, NoAction), (Cascade, NoAction));
    assert_eq!(checked(&stored("", cascade, ""), &idle_first), Ok(()));
    let both = swapped((Restrict, NoAction), (Restrict, NoAction));
    let follower = "; CREATE TABLE z(a REFERENCES t(a))";
    let stored_both = stored(restrict, restrict, follower);
    assert_eq!(checked(&stored_both, &both), Ok(()));
    // A key the plan changes is not one it keeps.
    let changed = swapped((SetNull, NoAction), (Restrict, NoAction));
    assert_eq!(checked(&stored(cascade, restrict, ""), &changed), Ok(()));
}

#[test]
fn a_composite_pair_is_refused_and_keys_to_different_parents_pass_in_any_order() {
    use ReferentialAction::{Cascade, NoAction, Restrict};
    let composite = "CREATE TABLE p(x, y, PRIMARY KEY (x, y)); CREATE TABLE t(a integer, b text, \
                     FOREIGN KEY (a, b) REFERENCES p(x, y) ON DELETE CASCADE, \
                     FOREIGN KEY (b, a) REFERENCES p(x, y) ON DELETE RESTRICT)";
    let other_way = keyed(vec![
        written("k1", &["b", "a"], "p", &["x", "y"], Restrict, NoAction),
        written("k2", &["a", "b"], "P", &["X", "y"], Cascade, NoAction),
    ]);
    lost(composite, &other_way, "the other order");
    let apart = "CREATE TABLE p(id INTEGER PRIMARY KEY); CREATE TABLE q(id INTEGER PRIMARY KEY); \
                 CREATE TABLE t(a integer, b text, \
                 FOREIGN KEY (a) REFERENCES p(id) ON DELETE CASCADE, \
                 FOREIGN KEY (b) REFERENCES q(id) ON DELETE RESTRICT)";
    let swapped = keyed(vec![
        written("k1", &["b"], "q", &["id"], Restrict, NoAction),
        written("k2", &["a"], "p", &["id"], Cascade, NoAction),
    ]);
    assert_eq!(checked(apart, &swapped), Ok(()));
}

#[test]
fn a_newer_table_with_a_key_to_the_same_parent_is_refused_where_the_order_shows() {
    use ReferentialAction::{Cascade, NoAction};
    let parent = "CREATE TABLE p(id INTEGER PRIMARY KEY); ";
    let mine = "CREATE TABLE t(a integer REFERENCES p(id) ON DELETE CASCADE, b text, UNIQUE (a)); ";
    let check = keyed(vec![written("k", &["a"], "p", &["id"], Cascade, NoAction)]);
    let linked = "CREATE TABLE y(p REFERENCES p(id) ON DELETE RESTRICT, \
                  t REFERENCES t(a) ON DELETE CASCADE); ";
    let newer = "`y` was made after this table";
    lost(&[parent, mine, linked].concat(), &check, newer);
    // Two that act the same, with a table that follows both.
    let cascades = "CREATE TABLE y(p INTEGER PRIMARY KEY REFERENCES p(id) ON DELETE CASCADE); ";
    let follows = "CREATE TABLE z(t REFERENCES t(a), y REFERENCES y(p))";
    lost(&[parent, mine, cascades, follows].concat(), &check, newer);
    let trigger = "CREATE TRIGGER carries AFTER DELETE ON y BEGIN SELECT 1; END";
    lost(&[parent, mine, cascades, trigger].concat(), &check, newer);
    // With nothing between the two tables their order does not show.
    let apart = "CREATE TABLE y(p REFERENCES p(id) ON DELETE RESTRICT)";
    assert_eq!(checked(&[parent, mine, apart].concat(), &check), Ok(()));
    // The other made before stays before.
    let older = [parent, linked, mine].concat();
    let older = ["PRAGMA foreign_keys = OFF; ", &older].concat();
    assert_eq!(checked(&older, &check), Ok(()));
    // A key to another parent.
    let elsewhere = "CREATE TABLE q(id INTEGER PRIMARY KEY); \
                     CREATE TABLE y(q REFERENCES q(id) ON DELETE RESTRICT, t REFERENCES t(a))";
    assert_eq!(checked(&[parent, mine, elsewhere].concat(), &check), Ok(()));
}

#[test]
fn keys_of_one_definition_are_each_matched_to_their_own_and_a_rename_is_still_kept() {
    use ReferentialAction::{Cascade, NoAction, Restrict};
    // `a` and `c` are one definition; named or not, the file holds three keys.
    let stored = |a: &str, b: &str, c: &str| {
        format!(
            "CREATE TABLE p(id INTEGER PRIMARY KEY); CREATE TABLE t(a integer, b text, \
             {a} FOREIGN KEY (a) REFERENCES p(id) ON DELETE CASCADE, \
             {b} FOREIGN KEY (b) REFERENCES p(id) ON DELETE RESTRICT, \
             {c} FOREIGN KEY (a) REFERENCES p(id) ON DELETE CASCADE)"
        )
    };
    let named = stored("CONSTRAINT a", "CONSTRAINT b", "CONSTRAINT c");
    let on_a = |name| written(name, &["a"], "p", &["id"], Cascade, NoAction);
    let on_b = |name| written(name, &["b"], "p", &["id"], Restrict, NoAction);
    let as_they_stand = keyed(vec![on_a("a"), on_b("b"), on_a("c")]);
    assert_eq!(checked(&named, &as_they_stand), Ok(()));
    assert_eq!(checked(&stored("", "", ""), &as_they_stand), Ok(()));
    let swapped = keyed(vec![on_a("a"), on_a("c"), on_b("b")]);
    lost(&named, &swapped, "the other order");
    // New names, in the other order: the keys are the ones that stood.
    let renamed = keyed(vec![on_b("x"), on_a("y"), on_a("z")]);
    lost(&named, &renamed, "the other order");
    // Two of one definition exchanged do what they did.
    let two = "CREATE TABLE p(id INTEGER PRIMARY KEY); CREATE TABLE t(a integer, b text, \
               CONSTRAINT y FOREIGN KEY (a) REFERENCES p(id) ON DELETE CASCADE, \
               CONSTRAINT x FOREIGN KEY (a) REFERENCES p(id) ON DELETE CASCADE)";
    assert_eq!(checked(two, &keyed(vec![on_a("x"), on_a("y")])), Ok(()));
}

/// A unique constraint, or with no name the primary key, as a mark lists it.
fn over(name: Option<&str>, columns: &[&str]) -> UniqueRule {
    UniqueRule::Constraint {
        name: name.map(ObjectLocalName::new),
        columns: columns.iter().map(|c| (*c).into()).collect(),
    }
}

/// A unique index as a mark lists it, standing under `stands_as`.
fn unique_index(name: &str, stands_as: &[&str]) -> UniqueRule {
    UniqueRule::Index {
        name: ObjectLocalName::new(name),
        stands_as: stands_as.iter().map(|n| ObjectLocalName::new(*n)).collect(),
    }
}

/// A mark that makes `rules`, in that order, for a database with the indexes
/// `indexes`.
fn ruled(indexes: &[&str], rules: Vec<UniqueRule>) -> RebuildCheck {
    RebuildCheck {
        indexes: indexes.iter().map(|n| ObjectLocalName::new(*n)).collect(),
        unique_rules: rules,
        ..mark()
    }
}

#[test]
fn unique_indexes_that_would_be_made_the_other_way_round_are_refused() {
    let stored = |first: &str, second: &str| {
        let index = |name: &str| match name {
            "z" => "CREATE UNIQUE INDEX z ON t(a)",
            _ => "CREATE UNIQUE INDEX y ON t(b) WHERE b IS NOT 'x'",
        };
        format!("{PLAIN}; {}; {}", index(first), index(second))
    };
    let by_name = ruled(
        &["y", "z"],
        vec![unique_index("y", &["y"]), unique_index("z", &["z"])],
    );
    lost(
        &stored("z", "y"),
        &by_name,
        "the index `z` was made before the index `y`",
    );
    lost(
        &stored("z", "y"),
        &by_name,
        "name them so that `z` sorts before `y`",
    );
    assert_eq!(checked(&stored("y", "z"), &by_name), Ok(()));
    // A rename keeps what the index does.
    let renamed = ruled(
        &["y", "z"],
        vec![unique_index("m", &["y"]), unique_index("z", &["z"])],
    );
    lost(&stored("z", "y"), &renamed, "so that `z` sorts before `m`");
    // One the plan changes has no order to keep.
    let changed = ruled(
        &["y", "z"],
        vec![unique_index("y", &[]), unique_index("z", &["z"])],
    );
    assert_eq!(checked(&stored("z", "y"), &changed), Ok(()));
    // Two of one definition are each matched to their own, in order.
    let twins = format!(
        "{PLAIN}; CREATE UNIQUE INDEX a ON t(a); CREATE UNIQUE INDEX b ON t(b); \
         CREATE UNIQUE INDEX c ON t(a)"
    );
    let as_made = ruled(
        &["a", "b", "c"],
        vec![
            unique_index("a", &["a", "c"]),
            unique_index("b", &["b"]),
            unique_index("c", &["a", "c"]),
        ],
    );
    assert_eq!(checked(&twins, &as_made), Ok(()));
    // Nor does one that is not unique: only the planner chooses by it.
    let plain = format!("{PLAIN}; CREATE INDEX z ON t(a); CREATE UNIQUE INDEX y ON t(b)");
    let one = ruled(&["y", "z"], vec![unique_index("y", &["y"])]);
    assert_eq!(checked(&plain, &one), Ok(()));
}

#[test]
fn constraints_that_would_be_made_the_other_way_round_are_refused() {
    let stored = |rules: &str| format!("CREATE TABLE t(a integer, b text, {rules})");
    let ab = ruled(
        &[],
        vec![over(Some("ua"), &["a"]), over(Some("ub"), &["b"])],
    );
    lost(
        &stored("UNIQUE(b), UNIQUE(a)"),
        &ab,
        "the key over (b) was made before the key over (a)",
    );
    lost(
        &stored("UNIQUE(b), UNIQUE(a)"),
        &ab,
        "name them so that `ub` sorts before `ua`",
    );
    assert_eq!(checked(&stored("UNIQUE(a), UNIQUE(b)"), &ab), Ok(()));
    // Over other columns, it is not the one that stood.
    let wider = ruled(
        &[],
        vec![over(Some("ua"), &["a"]), over(Some("ub"), &["b", "a"])],
    );
    assert_eq!(checked(&stored("UNIQUE(b), UNIQUE(a)"), &wider), Ok(()));
    // A repeat takes no index: SQLite keeps the first.
    let repeated = ruled(
        &[],
        vec![
            over(Some("u1"), &["a"]),
            over(Some("u2"), &["b"]),
            over(Some("u3"), &["a"]),
        ],
    );
    let twice = stored("UNIQUE(a), UNIQUE(b), UNIQUE(a)");
    assert_eq!(checked(&twice, &repeated), Ok(()));

    // The primary key is written first, whatever it is called.
    let keyed = ruled(&[], vec![over(None, &["b"]), over(Some("ua"), &["a"])]);
    lost(
        &stored("UNIQUE(a), PRIMARY KEY(b)"),
        &keyed,
        "writes the primary key first, and cannot keep that order yet",
    );
    assert_eq!(
        checked(&stored("PRIMARY KEY(b), UNIQUE(a)"), &keyed),
        Ok(())
    );

    // Every constraint is older than every index, before and after.
    let beside = format!("{}; CREATE UNIQUE INDEX i ON t(a)", stored("UNIQUE(b)"));
    // The added constraint over `a` is not the index over `a`.
    let added = ruled(
        &["i"],
        vec![
            over(Some("ua"), &["a"]),
            over(Some("ub"), &["b"]),
            unique_index("i", &["i"]),
        ],
    );
    assert_eq!(checked(&beside, &added), Ok(()));
}

#[test]
fn a_standing_item_goes_by_name_and_definition_then_by_definition_from_the_last_made() {
    let at = |stored: &[(Option<&str>, char)], written: &[(&str, char)]| {
        super::matched(stored, written, |s, w| s.0 == Some(w.0), |s, w| s.1 == w.1)
    };
    let (z, a, b) = ((Some("z"), 'x'), (Some("a"), 'y'), (Some("b"), 'x'));
    let written = [("a", 'y'), ("b", 'x')];
    // A survivor keeps its own, whether the dropped twin is older or newer.
    assert_eq!(at(&[z, a, b], &written), [None, Some(0), Some(1)]);
    assert_eq!(at(&[b, a, z], &written), [Some(1), Some(0), None]);
    // Of twins both renamed, the one made last keeps the place.
    assert_eq!(at(&[z, b], &[("w", 'x')]), [None, Some(0)]);
    let unnamed = (None, 'x');
    assert_eq!(
        at(&[unnamed, unnamed], &[("u", 'x'), ("v", 'x')]),
        [Some(0), Some(1)]
    );
    // A survivor is taken before a rename of its definition.
    assert_eq!(at(&[b, z], &[("b", 'x'), ("n", 'x')]), [Some(0), Some(1)]);
    // The same name over another definition is another thing.
    assert_eq!(at(&[a], &[("a", 'x')]), [None]);
    assert_eq!(at(&[b, a], &[("b", 'y'), ("a", 'x')]), [Some(1), Some(0)]);
    assert_eq!(at(&[a], &[]), [None]);
}

/// On a database file, as the commands ask it.
fn on_file(sql: &str, check: &RebuildCheck) -> Result<(), String> {
    let mut db = Fresh::file();
    db.connection()
        .execute_batch(&["PRAGMA foreign_keys = OFF; ", sql].concat())
        .expect(sql);
    precheck(db.connection(), check).map_err(|error| error.to_string())
}

#[test]
fn a_dropped_index_does_not_take_the_place_of_a_surviving_twin() {
    // `z` and `b` are over one column, `c` over another.
    let made = |names: [&str; 3]| {
        let index = |name: &str| {
            let column = if name == "c" { "b" } else { "a" };
            format!("CREATE UNIQUE INDEX {name} ON t({column})")
        };
        let [first, second, third] = names.map(index);
        format!("{PLAIN}; {first}; {second}; {third}")
    };
    // `z` is dropped.
    let without_z = ruled(
        &["z", "c", "b"],
        vec![unique_index("b", &["z", "b"]), unique_index("c", &["c"])],
    );
    let said = on_file(&made(["z", "c", "b"]), &without_z).expect_err("reordered");
    assert!(
        said.contains("the index `c` was made before the index `b`"),
        "{said}"
    );
    // With the dropped one the newer, the two that stay keep their order.
    assert_eq!(on_file(&made(["b", "c", "z"]), &without_z), Ok(()));

    // Both of one definition renamed: the one made last holds the place.
    let one = |name: &str| unique_index(name, &["z", "b"]);
    let c = || unique_index("c", &["c"]);
    let after = ruled(&["z", "c", "b"], vec![c(), one("w")]);
    assert_eq!(on_file(&made(["z", "c", "b"]), &after), Ok(()));
    let before = ruled(&["z", "c", "b"], vec![one("a_w"), c()]);
    let said = on_file(&made(["z", "c", "b"]), &before).expect_err("reordered");
    assert!(said.contains("was made before"), "{said}");

    // Two of one definition whose names change places show no order.
    let twins = format!("{PLAIN}; CREATE UNIQUE INDEX b ON t(a); CREATE UNIQUE INDEX a ON t(a)");
    let both = |name: &str| unique_index(name, &["a", "b"]);
    let as_named = ruled(&["a", "b"], vec![both("a"), both("b")]);
    assert_eq!(on_file(&twins, &as_named), Ok(()));
}

#[test]
fn a_dropped_key_does_not_take_the_place_of_a_surviving_twin() {
    use ReferentialAction::{Cascade, NoAction, Restrict};
    // `z` and `b` are one definition, `a` another to the same parent.
    let made = |names: [&str; 3]| {
        let key = |name: &str| {
            let (column, action) = match name {
                "a" => ("b", "RESTRICT"),
                _ => ("a", "CASCADE"),
            };
            format!("CONSTRAINT {name} FOREIGN KEY ({column}) REFERENCES p(id) ON DELETE {action}")
        };
        let [first, second, third] = names.map(key);
        format!(
            "CREATE TABLE p(id INTEGER PRIMARY KEY); \
             CREATE TABLE t(a integer, b text, {first}, {second}, {third})"
        )
    };
    // `z` is dropped, and the two that stay are written by name.
    let without_z = keyed(vec![
        written("a", &["b"], "p", &["id"], Restrict, NoAction),
        written("b", &["a"], "p", &["id"], Cascade, NoAction),
    ]);
    assert_eq!(on_file(&made(["z", "a", "b"]), &without_z), Ok(()));
    // The dropped one declared last, and the two that stay in the written order.
    assert_eq!(on_file(&made(["a", "b", "z"]), &without_z), Ok(()));
    lost(
        &made(["b", "a", "z"]),
        &without_z,
        "the foreign keys `b` and `a`",
    );
}
