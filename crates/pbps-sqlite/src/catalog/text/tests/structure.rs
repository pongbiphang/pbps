//! What the tokenizer reads, stated exactly. Each test names a property of
//! the subset and compares the whole result, so a field that moves is seen.

use super::super::{
    Conflict, Constraint, Deferral, Kind, Marked, Marker, Place, Reaction, TOKENS_READ, TableText,
    Target, Timing, index, qualifies, stored_trigger_head, table, trigger, trigger_head, view,
};
use super::facts::stored;
use crate::tests::Fresh;

fn t(sql: &str) -> TableText {
    table("t", sql).unwrap_or_else(|e| panic!("{sql}: {e}"))
}

fn names(columns: &[&str]) -> Vec<String> {
    columns.iter().map(|c| (*c).to_owned()).collect()
}

fn cons(name: Option<&str>, kind: Kind, place: Place) -> Constraint {
    Constraint {
        name: name.map(str::to_owned),
        kind,
        place,
    }
}

fn marked(marker: Marker, target: Target) -> Marked {
    Marked { marker, target }
}

#[test]
fn a_table_is_its_name_its_columns_in_order_and_nothing_it_does_not_hold() {
    let read = t("CREATE TABLE t(a int, \"b c\" text, [d] , `e`)");
    assert_eq!(read.name, "t");
    assert_eq!(read.columns, names(&["a", "b c", "d", "e"]));
    assert!(read.constraints.is_empty() && read.markers.is_empty());
}

#[test]
fn every_quoted_form_is_unquoted_for_the_table_a_column_and_a_constraint() {
    let read = t(
        "CREATE TABLE \"a\"\"b\"(`c``d` int, [e f] int, 'g''h' int, CONSTRAINT \"k\"\"1\" CHECK (1))",
    );
    assert_eq!(read.name, "a\"b");
    assert_eq!(read.columns, names(&["c`d", "e f", "g'h"]));
    assert_eq!(read.constraints[0].name.as_deref(), Some("k\"1"));
}

#[test]
fn the_type_is_skipped_whatever_it_holds_and_the_constraints_after_it_are_found() {
    for ty in [
        "",
        "int",
        "VARCHAR( 10 )",
        "DECIMAL(10, 2)",
        "UNSIGNED BIG INT",
        "\"my type\"",
        "[t]",
        "`x y`",
        "unsigned big int",
        "int(5)",
        "numeric(+3, -2)",
    ] {
        let read = t(&["CREATE TABLE t(a ", ty, " NOT NULL DEFAULT 5)"].concat());
        assert_eq!(read.columns, names(&["a"]), "{ty}");
        assert_eq!(
            read.constraints,
            vec![
                cons(None, Kind::NotNull, Place::Column(0)),
                cons(None, Kind::Default { text: "5".into() }, Place::Column(0)),
            ],
            "{ty}"
        );
    }
}

#[test]
fn a_column_named_like_a_keyword_sqlite_takes_bare_is_a_column() {
    let read = t(
        "CREATE TABLE t(key int, action int NOT NULL, generated int, match int, strict int, \"unique\" int)",
    );
    assert_eq!(
        read.columns,
        names(&["key", "action", "generated", "match", "strict", "unique"])
    );
    assert_eq!(read.constraints.len(), 1);
}

#[test]
fn column_level_constraints_are_found_with_their_names_in_the_order_written() {
    let read = t(
        "CREATE TABLE t(a int CONSTRAINT nn NOT NULL CONSTRAINT dd DEFAULT 5 CONSTRAINT ck CHECK (a > 0) CONSTRAINT uq UNIQUE CONSTRAINT rf REFERENCES p(id) ON DELETE CASCADE, b int PRIMARY KEY)",
    );
    assert_eq!(
        read.constraints,
        vec![
            cons(Some("nn"), Kind::NotNull, Place::Column(0)),
            cons(
                Some("dd"),
                Kind::Default { text: "5".into() },
                Place::Column(0)
            ),
            cons(
                Some("ck"),
                Kind::Check {
                    expression: "a > 0".into()
                },
                Place::Column(0)
            ),
            cons(
                Some("uq"),
                Kind::Unique {
                    columns: names(&["a"])
                },
                Place::Column(0)
            ),
            cons(
                Some("rf"),
                Kind::ForeignKey {
                    columns: names(&["a"]),
                    parent: "p".into(),
                    parent_columns: names(&["id"]),
                    on_delete: Some(Reaction::Cascade),
                    on_update: None,
                },
                Place::Column(0)
            ),
            cons(
                None,
                Kind::PrimaryKey {
                    columns: names(&["b"])
                },
                Place::Column(1)
            ),
        ]
    );
}

#[test]
fn table_level_constraints_follow_the_columns_and_keep_their_key_order() {
    let read = t(
        "CREATE TABLE t(a int, b int, CONSTRAINT pk PRIMARY KEY (b, a), UNIQUE (a, b), CONSTRAINT c CHECK (a < b), FOREIGN KEY (a, b) REFERENCES q)",
    );
    assert_eq!(
        read.constraints,
        vec![
            cons(
                Some("pk"),
                Kind::PrimaryKey {
                    columns: names(&["b", "a"])
                },
                Place::Table
            ),
            cons(
                None,
                Kind::Unique {
                    columns: names(&["a", "b"])
                },
                Place::Table
            ),
            cons(
                Some("c"),
                Kind::Check {
                    expression: "a < b".into()
                },
                Place::Table
            ),
            cons(
                None,
                Kind::ForeignKey {
                    columns: names(&["a", "b"]),
                    parent: "q".into(),
                    parent_columns: vec![],
                    on_delete: None,
                    on_update: None,
                },
                Place::Table
            ),
        ]
    );
}

#[test]
fn an_unnamed_constraint_has_no_name_and_the_tokenizer_invents_none() {
    let read =
        t("CREATE TABLE t(a int UNIQUE CHECK (a > 0) REFERENCES p, CHECK (a < 9), UNIQUE (a, a))");
    assert!(
        read.constraints.iter().all(|c| c.name.is_none()),
        "{read:?}"
    );
    assert_eq!(read.constraints.len(), 5);
}

#[test]
fn an_expression_is_its_text_between_the_parentheses_verbatim_with_its_edges_trimmed() {
    let read =
        t("CREATE TABLE t(a text, CHECK (  a <> ')' AND /* ) */ (a IN ('x', \"y\")) -- )\n ))");
    assert_eq!(
        read.constraints[0].kind,
        Kind::Check {
            expression: "a <> ')' AND /* ) */ (a IN ('x', \"y\")) -- )".into()
        }
    );
    // A comment ends at its first `*/`: what follows is code.
    let read = t("CREATE TABLE t(a int, CHECK (a /* /* */ > 0))");
    assert_eq!(
        read.constraints[0].kind,
        Kind::Check {
            expression: "a /* /* */ > 0".into()
        }
    );
}

#[test]
fn a_default_is_the_text_after_default_in_one_of_the_listed_forms() {
    for default in [
        "1",
        "(1)",
        "-5",
        "+5",
        "- 5",
        "1.5e3",
        "1e+5",
        "0x1F",
        ".5",
        "'it''s'",
        "x'ab'",
        "NULL",
        "true",
        "CURRENT_TIMESTAMP",
        "( 'a' || 'b' )",
        "('x)' )",
        "((1))",
        "(1 /* ) */)",
    ] {
        let read = t(&["CREATE TABLE t(a int DEFAULT ", default, " NOT NULL)"].concat());
        assert_eq!(
            read.constraints,
            vec![
                cons(
                    None,
                    Kind::Default {
                        text: default.to_owned()
                    },
                    Place::Column(0)
                ),
                cons(None, Kind::NotNull, Place::Column(0)),
            ],
            "{default}"
        );
    }
}

#[test]
fn a_foreign_key_clause_gives_its_parent_columns_and_actions() {
    let read = t(
        "CREATE TABLE t(a int, b int, c int, FOREIGN KEY (a) REFERENCES \"p\"(\"id\") ON UPDATE NO ACTION ON DELETE SET DEFAULT, FOREIGN KEY (b) REFERENCES p ON DELETE SET NULL, FOREIGN KEY (c) REFERENCES p(id) ON DELETE RESTRICT ON UPDATE CASCADE)",
    );
    let actions: Vec<_> = read
        .constraints
        .iter()
        .map(|c| match &c.kind {
            Kind::ForeignKey {
                on_delete,
                on_update,
                parent_columns,
                ..
            } => (*on_delete, *on_update, parent_columns.len()),
            other @ (Kind::PrimaryKey { .. }
            | Kind::Unique { .. }
            | Kind::Check { .. }
            | Kind::NotNull
            | Kind::Null
            | Kind::Default { .. }) => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(
        actions,
        vec![
            (Some(Reaction::SetDefault), Some(Reaction::NoAction), 1),
            (Some(Reaction::SetNull), None, 0),
            (Some(Reaction::Restrict), Some(Reaction::Cascade), 1),
        ]
    );
}

#[test]
fn every_feature_the_model_cannot_hold_is_a_marker_that_says_where_it_is() {
    let read = t(
        "CREATE TABLE t(a text COLLATE nocase, b int NOT NULL ON CONFLICT IGNORE, c integer PRIMARY KEY DESC ON CONFLICT FAIL AUTOINCREMENT, d int, e int GENERATED ALWAYS AS (d + 1) STORED, f int AS (d) VIRTUAL, g int AS (d), h int REFERENCES p(id) MATCH FULL NOT DEFERRABLE INITIALLY DEFERRED, UNIQUE (a COLLATE rtrim DESC, d) ON CONFLICT REPLACE, FOREIGN KEY (d) REFERENCES p DEFERRABLE INITIALLY IMMEDIATE) STRICT, WITHOUT ROWID",
    );
    let ids: Vec<usize> = (0..read.constraints.len()).collect();
    assert_eq!(ids.len(), 5, "{:?}", read.constraints);
    // The constraints, to say which marker is on which.
    let by_kind = |wanted: &str| {
        read.constraints
            .iter()
            .position(|c| match (&c.kind, wanted) {
                (Kind::NotNull, "not null") | (Kind::PrimaryKey { .. }, "primary") => true,
                (Kind::ForeignKey { columns, .. }, "fk-column") => columns == &names(&["h"]),
                (Kind::ForeignKey { columns, .. }, "fk-table") => columns == &names(&["d"]),
                (Kind::Unique { .. }, "unique") => true,
                _ => false,
            })
            .unwrap_or_else(|| panic!("{wanted}"))
    };
    let (not_null, primary, fk_column, fk_table, unique) = (
        by_kind("not null"),
        by_kind("primary"),
        by_kind("fk-column"),
        by_kind("fk-table"),
        by_kind("unique"),
    );
    let expected = vec![
        marked(
            Marker::Collate {
                name: "nocase".into(),
            },
            Target::Column(0),
        ),
        marked(
            Marker::Conflict(Conflict::Ignore),
            Target::Constraint(not_null),
        ),
        marked(
            Marker::KeyDirection {
                position: 0,
                descending: true,
            },
            Target::Constraint(primary),
        ),
        marked(
            Marker::Conflict(Conflict::Fail),
            Target::Constraint(primary),
        ),
        marked(Marker::Autoincrement, Target::Constraint(primary)),
        marked(Marker::Generated { stored: Some(true) }, Target::Column(4)),
        marked(
            Marker::Generated {
                stored: Some(false),
            },
            Target::Column(5),
        ),
        marked(Marker::Generated { stored: None }, Target::Column(6)),
        marked(
            Marker::Match {
                name: "FULL".into(),
            },
            Target::Constraint(fk_column),
        ),
        marked(
            Marker::Deferrable { not: true },
            Target::Constraint(fk_column),
        ),
        marked(
            Marker::Initially(Deferral::Deferred),
            Target::Constraint(fk_column),
        ),
        marked(
            Marker::Deferrable { not: false },
            Target::Constraint(fk_table),
        ),
        marked(
            Marker::Initially(Deferral::Immediate),
            Target::Constraint(fk_table),
        ),
        marked(
            Marker::KeyCollate {
                position: 0,
                name: "rtrim".into(),
            },
            Target::Constraint(unique),
        ),
        marked(
            Marker::KeyDirection {
                position: 0,
                descending: true,
            },
            Target::Constraint(unique),
        ),
        marked(
            Marker::Conflict(Conflict::Replace),
            Target::Constraint(unique),
        ),
        marked(Marker::Strict, Target::Table),
        marked(Marker::WithoutRowid, Target::Table),
    ];
    let mut found = read.markers.clone();
    let mut wanted = expected;
    // Order is by position in the text, which the vectors already follow, but
    // a table constraint's markers come after its siblings': compare as sets.
    let key = |m: &Marked| format!("{m:?}");
    found.sort_by_key(key);
    wanted.sort_by_key(key);
    assert_eq!(found, wanted);
}

#[test]
fn a_not_deferrable_foreign_key_and_a_deferrable_one_are_two_markers_not_none() {
    let read = t("CREATE TABLE t(a int REFERENCES p NOT DEFERRABLE, b int REFERENCES p)");
    assert_eq!(
        read.markers,
        vec![marked(
            Marker::Deferrable { not: true },
            Target::Constraint(0)
        )]
    );
}

#[test]
fn what_the_engine_rewrites_is_in_the_subset() {
    let read = t(
        "CREATE TABLE \"t\" (\n    \"id\" integer NOT NULL,\n    \"quantity\" integer, \"z\" integer NOT NULL DEFAULT 0,\n    PRIMARY KEY (\"id\"),\n    CONSTRAINT \"c_qty\" CHECK (\"quantity\" >= 0)\n, CONSTRAINT \"c_z\" CHECK (z >= 0))",
    );
    assert_eq!(read.columns, names(&["id", "quantity", "z"]));
    let checks: Vec<_> = read
        .constraints
        .iter()
        .filter_map(|c| match &c.kind {
            Kind::Check { expression } => {
                Some((c.name.clone().expect("named"), expression.clone()))
            }
            Kind::PrimaryKey { .. }
            | Kind::Unique { .. }
            | Kind::ForeignKey { .. }
            | Kind::NotNull
            | Kind::Null
            | Kind::Default { .. } => None,
        })
        .collect();
    assert_eq!(
        checks,
        vec![
            ("c_qty".to_owned(), "\"quantity\" >= 0".to_owned()),
            ("c_z".to_owned(), "z >= 0".to_owned()),
        ]
    );
}

#[test]
fn an_index_is_its_name_table_entries_and_predicate() {
    let read = index("i", "CREATE UNIQUE INDEX \"i\" ON \"t\" (\"owner\", \"qty\" DESC, lower(c), (a + b)) WHERE qty IS NOT NULL AND (c <> ')' OR a /* ) */ < 3)").expect("reads");
    assert_eq!(read.name, "i");
    assert_eq!(read.table, "t");
    assert!(read.unique);
    assert_eq!(read.entries, 4);
    assert_eq!(
        read.filter.as_deref(),
        Some("qty IS NOT NULL AND (c <> ')' OR a /* ) */ < 3)")
    );
    let plain = index("i", "CREATE INDEX i ON t(a)").expect("reads");
    assert!(!plain.unique && plain.filter.is_none() && plain.entries == 1);
}

#[test]
fn a_view_is_its_name_column_list_and_body_verbatim() {
    let read = view(
        "v",
        "CREATE VIEW \"v\" AS SELECT a /* ; */ FROM t -- AS\n WHERE b > 0\n",
    )
    .expect("reads");
    assert_eq!(read.name, "v");
    assert_eq!(read.column_list, None);
    assert_eq!(read.body, "SELECT a /* ; */ FROM t -- AS\n WHERE b > 0");
    let listed = view(
        "v",
        "CREATE VIEW v (\"x y\", [z]) AS WITH x AS (SELECT 1) SELECT * FROM x",
    )
    .expect("reads");
    assert_eq!(listed.column_list, Some(names(&["x y", "z"])));
    assert_eq!(listed.body, "WITH x AS (SELECT 1) SELECT * FROM x");
}

#[test]
fn generated_and_always_without_an_as_are_words_of_a_type_and_not_a_generated_column() {
    // Neither is reserved, so `generated always` ends a type until an `AS`
    // follows; the engine cuts them from the declared type, and no marker is
    // made for what is not there.
    let read =
        t("CREATE TABLE t(a int GENERATED ALWAYS, b generated, c int GENERATED ALWAYS AS (a))");
    assert_eq!(read.columns, names(&["a", "b", "c"]));
    assert_eq!(
        read.markers,
        vec![marked(
            Marker::Generated { stored: None },
            Target::Column(2)
        )]
    );
}

#[test]
fn an_index_counts_its_entries_by_the_commas_at_its_own_level() {
    let read = index(
        "i",
        "CREATE INDEX i ON t(max(a, b), (c, d) > (1, 2), coalesce(e, 'x,y'))",
    )
    .expect("reads");
    assert_eq!(read.entries, 3);
}

/// What the engine keeps after the `AS` of a view and the `WHERE` of an index,
/// as the text stands when it is stored.
const TAILS: &[(&str, &str)] = &[
    // (the statement given to the engine, the text expected after the token)
    ("SELECT a FROM t -- note", "SELECT a FROM t -- note"),
    ("SELECT a FROM t /* why */", "SELECT a FROM t /* why */"),
    ("SELECT a FROM t\n-- note\n", "SELECT a FROM t\n-- note"),
    ("SELECT a FROM t;", "SELECT a FROM t"),
    ("SELECT a FROM t; -- note", "SELECT a FROM t"),
    (
        "SELECT a FROM t /* a */ -- b\n /* c */",
        "SELECT a FROM t /* a */ -- b\n /* c */",
    ),
    ("/* c */ SELECT a FROM t", "/* c */ SELECT a FROM t"),
    ("-- c\n SELECT a FROM t", "-- c\n SELECT a FROM t"),
    ("\n\n  SELECT a FROM t   \n\n", "SELECT a FROM t"),
    ("SELECT a FROM t -- note\n;", "SELECT a FROM t -- note"),
];

#[test]
fn a_views_body_runs_from_the_as_to_the_end_of_the_stored_text_comments_included() {
    for (given, expected) in TAILS {
        let mut fresh = Fresh::memory();
        let c = fresh.connection();
        c.execute_batch("CREATE TABLE t(a int, b int)")
            .expect("table");
        c.execute_batch(&["CREATE VIEW v AS ", given].concat())
            .expect("the engine takes it");
        let (_, sql) = stored(c, "view").remove(0);
        let read = view("v", &sql).unwrap_or_else(|e| panic!("{given:?}: {sql:?}: {e}"));
        assert_eq!(read.body, *expected, "{given:?} stored as {sql:?}");
        // The stored text ends with what was read, so nothing the engine kept
        // was cut, and a body begins at the token after `AS`.
        assert!(
            sql.ends_with(&read.body),
            "{sql:?} does not end with {:?}",
            read.body
        );
        // Written back as the emitter writes a body, the engine stores the
        // same text and the same body comes out: a fixed point.
        let tail = if read
            .body
            .rsplit('\n')
            .next()
            .is_some_and(|l| l.contains("--"))
            && !read.body.ends_with("*/")
        {
            "\n"
        } else {
            ""
        };
        c.execute_batch(&["CREATE VIEW w AS ", &read.body, tail].concat())
            .expect("rebuilt");
        let again = stored(c, "view")
            .into_iter()
            .find(|(n, _)| n == "w")
            .expect("w")
            .1;
        assert_eq!(
            view("w", &again).expect("reads").body,
            read.body,
            "{given:?}"
        );
    }
}

#[test]
fn an_indexs_predicate_runs_from_the_where_to_the_end_of_the_stored_text_comments_included() {
    for (given, expected) in [
        ("b > 0 -- note", "b > 0 -- note"),
        ("b > 0 /* why */", "b > 0 /* why */"),
        ("b > 0\n-- note\n", "b > 0\n-- note"),
        ("b > 0;", "b > 0"),
        ("/* c */ b > 0", "/* c */ b > 0"),
        ("-- c\n b > 0", "-- c\n b > 0"),
        ("  b > 0   \n", "b > 0"),
        ("/* d */ b > 0 /* e */ -- f\n", "/* d */ b > 0 /* e */ -- f"),
        ("b > 0 -- note\n;", "b > 0 -- note"),
    ] {
        let mut fresh = Fresh::memory();
        let c = fresh.connection();
        c.execute_batch("CREATE TABLE t(a int, b int)")
            .expect("table");
        c.execute_batch(&["CREATE INDEX i ON t(a) WHERE ", given].concat())
            .expect("the engine takes it");
        let (_, sql) = stored(c, "index").remove(0);
        let read = index("i", &sql).unwrap_or_else(|e| panic!("{given:?}: {sql:?}: {e}"));
        assert_eq!(
            read.filter.as_deref(),
            Some(expected),
            "{given:?} stored as {sql:?}"
        );
        assert!(
            sql.trim_end_matches(crate::lexis::is_space)
                .ends_with(expected),
            "{sql:?}"
        );
        let tail = if expected
            .rsplit('\n')
            .next()
            .is_some_and(|l| l.contains("--"))
            && !expected.ends_with("*/")
        {
            "\n"
        } else {
            ""
        };
        c.execute_batch(&["CREATE INDEX j ON t(a) WHERE ", expected, tail].concat())
            .expect("rebuilt");
        let again = stored(c, "index")
            .into_iter()
            .find(|(n, _)| n == "j")
            .expect("j")
            .1;
        assert_eq!(
            index("j", &again).expect("reads").filter.as_deref(),
            Some(expected),
            "{given:?}"
        );
    }
}

#[test]
fn a_predicate_or_a_body_with_nothing_but_comments_after_the_token_is_refused() {
    for sql in [
        "CREATE INDEX i ON t(a) WHERE -- nothing\n",
        "CREATE INDEX i ON t(a) WHERE /* nothing */",
    ] {
        assert!(
            index("i", sql).unwrap_err().what().contains("no predicate"),
            "{sql}"
        );
    }
    for sql in [
        "CREATE VIEW v AS -- nothing\n",
        "CREATE VIEW v AS /* nothing */",
    ] {
        assert!(
            view("v", sql).unwrap_err().what().contains("no body"),
            "{sql}"
        );
    }
}

#[test]
fn a_temporary_view_is_refused_as_one_and_not_as_a_missing_word() {
    let refused = view("v", "CREATE TEMP VIEW v AS SELECT 1").expect_err("refused");
    assert!(refused.what().contains("temporary view"), "{refused}");
    assert!(
        view("v", "CREATE TEMPORARY VIEW v AS SELECT 1")
            .unwrap_err()
            .what()
            .contains("temporary view")
    );
}

/// U+FEFF where a token starts is white space to the engine, and every reader
/// of this tokenizer takes it so. Inside a name it is part of the name.
#[test]
fn a_byte_order_mark_is_space_only_where_a_token_starts() {
    let mut fresh = Fresh::memory();
    let sql = "CREATE TABLE t(\u{feff}a, b\u{feff}, \"\u{feff}c\", \
               CHECK (\u{feff}t.\u{feff}a > 0))";
    fresh.connection().execute_batch(sql).expect("the engine");
    let read = t(sql);
    let found = read.columns;
    assert_eq!(found, ["a", "b\u{feff}", "\u{feff}c"]);
    assert!(qualifies("\u{feff}t.a > 0", "t"));
    assert!(!qualifies("t\u{feff}.a > 0", "t"));
    let head = trigger_head("\u{feff}AFTER UPDATE OF \u{feff}a, b\u{feff} \u{feff}ON t");
    assert_eq!(
        head.map(|head| head.update_of),
        Some(names(&["a", "b\u{feff}"]))
    );
}

#[test]
fn a_triggers_head_gives_its_timing_and_the_columns_of_update_of() {
    let head =
        |definition: &str| trigger_head(definition).map(|head| (head.timing, head.update_of));
    for (definition, timing, columns) in [
        ("INSERT ON t BEGIN SELECT 1; END", Timing::Before, &[][..]),
        (
            "before delete on t BEGIN SELECT 1; END",
            Timing::Before,
            &[],
        ),
        ("AFTER UPDATE ON t BEGIN SELECT 1; END", Timing::After, &[]),
        (
            "-- c\n INSTEAD /* of */ OF INSERT ON v BEGIN SELECT 1; END",
            Timing::InsteadOf,
            &[],
        ),
        (
            "AFTER UPDATE OF a, \"b c\", [on], `d`, 'e' ON t BEGIN SELECT 1; END",
            Timing::After,
            &["a", "b c", "on", "d", "e"],
        ),
    ] {
        assert_eq!(
            head(definition),
            Some((timing, names(columns))),
            "{definition}"
        );
    }
    // Negative: a head the engine refuses too is not read.
    for definition in [
        "",
        "ON t BEGIN SELECT 1; END",
        "INSTEAD INSERT ON t BEGIN SELECT 1; END",
        "AFTER TRUNCATE ON t BEGIN SELECT 1; END",
        "AFTER UPDATE OF ON t BEGIN SELECT 1; END",
        "AFTER UPDATE OF a, ON t BEGIN SELECT 1; END",
        "AFTER INSERT t BEGIN SELECT 1; END",
    ] {
        assert_eq!(head(definition), None, "{definition}");
        let mut fresh = Fresh::memory();
        fresh
            .connection()
            .execute_batch("CREATE TABLE t(a)")
            .expect("table");
        assert!(
            fresh
                .connection()
                .execute_batch(&format!("CREATE TRIGGER g {definition}"))
                .is_err(),
            "{definition}"
        );
    }
}

/// A statement as the engine stores it, with its head read from the front only:
/// what follows `ON`, a body or a `WHEN` of any shape, never decides it. Each is
/// taken by the engine and read back from `sqlite_schema` (measured), and the
/// head is the one the engine fires it by.
#[test]
fn a_stored_triggers_head_is_what_precedes_its_on_whatever_follows_it() {
    let mut fresh = Fresh::memory();
    let c = fresh.connection();
    c.execute_batch(
        "CREATE TABLE t(a, b, \"on\"); CREATE TABLE \"begin\"(x); CREATE TABLE l(n); \
         CREATE VIEW v AS SELECT a FROM t",
    )
    .expect("tables");
    // (the statement after `CREATE TRIGGER g`, the event, the columns of OF)
    let cases: [(&str, &str, &[&str]); 8] = [
        // `UPDATE OF` in a string and a comment of the body is not the head's.
        (
            "AFTER INSERT ON t BEGIN INSERT INTO l VALUES ('UPDATE OF zz'); /* UPDATE OF a */ END",
            "insert",
            &[],
        ),
        // `BEGIN` in a string, and as a quoted table name.
        (
            "AFTER UPDATE OF a ON t WHEN new.a <> 'BEGIN' BEGIN INSERT INTO l VALUES ('BEGIN'); END",
            "update",
            &["a"],
        ),
        (
            "AFTER DELETE ON \"begin\" BEGIN SELECT 1; END",
            "delete",
            &[],
        ),
        // A comment before `BEGIN`, of either kind, and one holding the word.
        (
            "AFTER INSERT ON t /* BEGIN */ BEGIN SELECT 1; END",
            "insert",
            &[],
        ),
        (
            "AFTER INSERT ON t -- BEGIN\n BEGIN SELECT 1; END",
            "insert",
            &[],
        ),
        // A `WHEN` with a `CASE ... END` before `BEGIN`.
        (
            "AFTER UPDATE OF b ON t WHEN CASE WHEN new.b > 0 THEN 1 ELSE 0 END BEGIN SELECT 1; END",
            "update",
            &["b"],
        ),
        // A quoted `on` in the list is a name, and ends nothing.
        (
            "AFTER UPDATE OF \"on\", a ON t BEGIN SELECT 1; END",
            "update",
            &["on", "a"],
        ),
        (
            "INSTEAD OF UPDATE OF a ON v BEGIN SELECT 1; END",
            "update",
            &["a"],
        ),
    ];
    for (n, (definition, _, _)) in cases.into_iter().enumerate() {
        c.execute_batch(&format!("CREATE TRIGGER g{n} {definition}"))
            .unwrap_or_else(|e| panic!("{definition}: {e}"));
    }
    let triggers = stored(c, "trigger");
    assert_eq!(triggers.len(), cases.len());
    for ((name, sql), (definition, event, columns)) in triggers.iter().zip(cases) {
        let head = stored_trigger_head(name, sql).unwrap_or_else(|| panic!("{definition}"));
        assert_eq!(
            (head.event, head.update_of),
            (event, names(columns)),
            "{sql}"
        );
        // The same as the whole statement read and its definition read again.
        let whole = trigger(name, sql).expect("read");
        assert_eq!(
            trigger_head(&whole.definition),
            stored_trigger_head(name, sql)
        );
    }
    // What `UPDATE OF` in a body means to the engine: nothing. A trigger `AFTER
    // INSERT` whose body says it fires on an insert and not on an update.
    c.execute_batch("INSERT INTO t(a) VALUES (1)")
        .expect("insert");
    c.execute_batch("UPDATE t SET a = 2").expect("update");
    let fired = c
        .query("SELECT n FROM l WHERE n = 'UPDATE OF zz'", &[])
        .expect("log");
    assert_eq!(fired.len(), 1);
    // Negative: a statement that is not a trigger's, or whose head is not one.
    for sql in [
        "CREATE TRIGGER main.g AFTER INSERT ON t BEGIN SELECT 1; END",
        "CREATE TABLE g(a)",
        "CREATE TRIGGER g AFTER TRUNCATE ON t BEGIN SELECT 1; END",
        "CREATE TRIGGER g AFTER INSERT",
        "CREATE TRIGGER g AFTER INSERT ON",
        "CREATE TRIGGER g AFTER INSERT ON main.",
        "CREATE TRIGGER g AFTER UPDATE OF a, ON t BEGIN SELECT 1; END",
        // A statement the tokenizer cannot read whole stays unread, whatever
        // its head is.
        "CREATE TRIGGER g AFTER INSERT ON t BEGIN SELECT 'x; END",
        "CREATE TRIGGER g AFTER INSERT ON t BEGIN SELECT 1; /* END",
    ] {
        assert_eq!(stored_trigger_head("g", sql), None, "{sql}");
    }
}

/// One tokenizing gives what two gave: the statement read, and what follows its
/// name read again. Compared on statements of every kind of outcome, so a case
/// in which they differ is a failure here.
#[test]
fn a_stored_triggers_head_is_what_the_statement_then_its_definition_gave() {
    let pair = |name: &str, sql: &str| {
        trigger(name, sql)
            .ok()
            .and_then(|text| trigger_head(&text.definition))
    };
    for sql in [
        "CREATE TRIGGER g AFTER INSERT ON t BEGIN SELECT 1; END",
        "CREATE TRIGGER g AFTER UPDATE OF a, b ON main.t FOR EACH ROW BEGIN SELECT 1; END",
        "CREATE TRIGGER \"g\" INSTEAD OF DELETE ON v BEGIN SELECT 1; END",
        "CREATE /* c */ TRIGGER g -- c\n BEFORE UPDATE OF \"on\" ON t BEGIN SELECT 1; END",
        "CREATE TRIGGER g AFTER UPDATE OF on ON t BEGIN SELECT 1; END",
        "CREATE TRIGGER g AFTER UPDATE ON t WHEN new.a IN (1, 2) BEGIN SELECT 1; END",
        "CREATE TRIGGER g AFTER UPDATE OF a ON t WHEN 'ON x' = 'ON x' BEGIN SELECT 1; END",
        "CREATE TRIGGER \u{feff}g AFTER INSERT ON t BEGIN SELECT 1; END",
        "CREATE TRIGGER g AFTER INSERT ON \"t BEGIN SELECT 1; END",
        "CREATE TRIGGER g AFTER INSERT ON t BEGIN SELECT 'x; END",
        "CREATE TRIGGER g AFTER INSERT ON t BEGIN SELECT [x; END",
        "CREATE TRIGGER g AFTER INSERT ON t BEGIN SELECT 1; /* END",
        "CREATE TRIGGER g AFTER INSERT ON",
        "CREATE TRIGGER g AFTER INSERT ON main. BEGIN SELECT 1; END",
        "CREATE TRIGGER g",
        "CREATE TRIGGER",
        "CREATE TRIGGER main.g AFTER INSERT ON t BEGIN SELECT 1; END",
        "CREATE TRIGGER g AFTER TRUNCATE ON t BEGIN SELECT 1; END",
        "CREATE TRIGGER g AFTER UPDATE OF a, ON t BEGIN SELECT 1; END",
        "CREATE VIEW g AS SELECT 1",
        "",
    ] {
        assert_eq!(stored_trigger_head("g", sql), pair("g", sql), "{sql}");
    }
}

/// The `IF NOT EXISTS` the engine loads from a catalog edited by hand and never
/// stores itself is skipped by the head and by nothing else (DEC-3427.1): the
/// model reader still refuses it, and `TEMP` stays unread by both. Every
/// positive row was loaded and fired by the bundled engine when it was measured,
/// the bare `if` one excepted: the engine refuses that file when it opens it.
#[test]
fn a_hand_edited_triggers_head_is_read_with_its_if_not_exists() {
    for (sql, event, columns) in [
        (
            "CREATE TRIGGER g AFTER INSERT ON t BEGIN SELECT 1; END",
            "insert",
            &[][..],
        ),
        (
            "CREATE TRIGGER IF NOT EXISTS g AFTER INSERT ON t BEGIN SELECT 1; END",
            "insert",
            &[],
        ),
        (
            "create trigger if not exists g after insert on t begin select 1; end",
            "insert",
            &[],
        ),
        (
            "CREATE TRIGGER If Not Exists g AFTER DELETE ON t BEGIN SELECT 1; END",
            "delete",
            &[],
        ),
        (
            "CREATE TRIGGER IF NOT EXISTS g INSTEAD OF UPDATE OF a, \"b\" ON v BEGIN SELECT 1; END",
            "update",
            &["a", "b"],
        ),
        (
            "CREATE/*1*/TRIGGER/*2*/IF/*3*/NOT --4\n EXISTS/*5*/g/*6*/AFTER INSERT ON t BEGIN SELECT 1; END",
            "insert",
            &[],
        ),
        // A name that spells a prefix is a name where the engine takes it for one.
        (
            "CREATE TRIGGER IF NOT EXISTS if AFTER INSERT ON t BEGIN SELECT 1; END",
            "insert",
            &[],
        ),
        (
            "CREATE TRIGGER IF NOT EXISTS \"if\" AFTER INSERT ON t BEGIN SELECT 1; END",
            "insert",
            &[],
        ),
        (
            "CREATE TRIGGER \"if\" AFTER INSERT ON t BEGIN SELECT 1; END",
            "insert",
            &[],
        ),
        (
            "CREATE TRIGGER temp AFTER INSERT ON t BEGIN SELECT 1; END",
            "insert",
            &[],
        ),
        (
            "CREATE TRIGGER \"temporary\" AFTER INSERT ON t BEGIN SELECT 1; END",
            "insert",
            &[],
        ),
        (
            "CREATE TRIGGER IF NOT EXISTS temp AFTER INSERT ON t BEGIN SELECT 1; END",
            "insert",
            &[],
        ),
        // The engine loads this as a trigger named `AFTER` (measured).
        (
            "CREATE TRIGGER IF NOT EXISTS AFTER INSERT ON t BEGIN SELECT 1; END",
            "insert",
            &[],
        ),
        // The engine refuses a file with a bare `if` trigger when it opens it
        // (measured), so this row is read and never reached by a loaded file.
        (
            "CREATE TRIGGER if AFTER INSERT ON t BEGIN SELECT 1; END",
            "insert",
            &[],
        ),
    ] {
        let head = stored_trigger_head("g", sql).unwrap_or_else(|| panic!("{sql}"));
        assert_eq!(
            (head.event, head.update_of),
            (event, names(columns)),
            "{sql}"
        );
    }
    // Negative, the model reader's: it keeps its subset, so a prefixed text is no
    // trigger named `g` to it (the catalog test pins the warning).
    let prefixed = "CREATE TRIGGER IF NOT EXISTS g AFTER INSERT ON t BEGIN SELECT 1; END";
    let read = trigger("g", prefixed).map(|text| text.name);
    assert_ne!(read.as_deref().ok(), Some("g"), "{prefixed}");
    // Negative: what is no `IF NOT EXISTS`, or not in the order the engine takes,
    // stays unread, and so does `TEMP`, which the rehearsal could not replay: the
    // stored text would make the trigger a temporary one that `DROP TRIGGER main.`
    // does not reach (measured on the bundled library).
    for sql in [
        "CREATE TEMP TRIGGER g AFTER INSERT ON t BEGIN SELECT 1; END",
        "CREATE TEMPORARY TRIGGER g AFTER INSERT ON t BEGIN SELECT 1; END",
        "CREATE TEMP TRIGGER IF NOT EXISTS g AFTER INSERT ON t BEGIN SELECT 1; END",
        "CREATE TRIGGER main.g AFTER INSERT ON t BEGIN SELECT 1; END",
        "CREATE TRIGGER IF NOT EXISTS main.g AFTER INSERT ON t BEGIN SELECT 1; END",
        "CREATE TRIGGER IF NOT g AFTER INSERT ON t BEGIN SELECT 1; END",
        "CREATE TRIGGER IF EXISTS g AFTER INSERT ON t BEGIN SELECT 1; END",
        "CREATE TRIGGER NOT EXISTS g AFTER INSERT ON t BEGIN SELECT 1; END",
        "CREATE TRIGGER IF NOT EXISTS",
        "CREATE IF NOT EXISTS TRIGGER g AFTER INSERT ON t BEGIN SELECT 1; END",
    ] {
        assert_eq!(stored_trigger_head("g", sql), None, "{sql}");
    }
}

/// Reading a table costs what its text is long: a type's arguments and a
/// group are read where they stand, not looked for among all the tokens.
#[test]
fn a_wide_table_reads_each_token_a_bounded_number_of_times() {
    let read = |count: usize| {
        let columns: Vec<String> = (0..count)
            .map(|at| format!("c{at} varchar(10) NOT NULL DEFAULT ('x') CHECK (c{at} <> '')"))
            .collect();
        let sql = format!("CREATE TABLE t ({})", columns.join(", "));
        TOKENS_READ.set(0);
        table("t", &sql).expect("read");
        TOKENS_READ.get()
    };
    let (small, large) = (read(100), read(400));
    // More than the tokens of 100 columns, so a count that saw little does not
    // pass.
    assert!(small >= 1_800, "{small}");
    assert!(
        large <= 5 * small,
        "{small} for 100 columns, {large} for 400"
    );
}
