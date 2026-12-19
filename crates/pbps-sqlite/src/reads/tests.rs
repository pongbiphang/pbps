use super::*;

use Hold::{CannotSay, Held, NotHeld};

/// What the bundled engine (SQLite 3.54.1) says of a text and a column, by the
/// drop itself. Rows: a name a call, a type or a collation spells is not held;
/// one the text reads is, folded away or not (`0 AND c` is still `c` to a
/// drop, which resolves names without folding); anything the engine will not
/// take, or the probe cannot ask, is "cannot say" and never "not held".
#[test]
fn the_engine_says_whether_a_text_holds_a_column() {
    for (text, column, expected) in [
        // Spelt like a name, held by none.
        ("length(b) > 0", "length", NotHeld),
        ("\"length\"(b) > 0", "length", NotHeld),
        ("CAST(b AS c) > 0", "c", NotHeld),
        ("(CAST(b AS c))", "c", NotHeld),
        ("(b COLLATE nocase) > 0", "nocase", NotHeld),
        ("json_extract(b,'$.c') > 0", "c", CannotSay),
        ("null", "null", NotHeld),
        ("random() > 0", "random", NotHeld),
        // Held.
        ("length(b) > 0", "b", Held),
        ("b > 0", "b", Held),
        ("(b + 1)", "b", Held),
        ("a IS NOT NULL AND b > 0", "a", Held),
        ("CASE WHEN b > 0 THEN a ELSE 0 END > 0", "a", Held),
        ("length > 0", "length", Held),
        ("`b` > 0", "b", Held),
        ("[b] > 0", "b", Held),
        ("B > 0", "b", Held),
        ("\"c\" > 0", "c", Held),
        ("json_extract(b,'$.c') > 0", "b", Held),
        // A name that binds to the column while it stands and to something else
        // once it is gone: a drop is accepted and the text means another thing.
        ("true > 0", "true", Held),
        ("false OR b", "false", Held),
        ("TRUE", "true", Held),
        ("True AND b", "True", Held),
        ("\"true\" > 0", "true", Held),
        ("length(length)", "length", Held),
        ("date('now') > b", "b", Held),
        ("true > 0", "b", CannotSay),
        // What the compile of a SELECT folds away, a rename does not.
        ("a > 0 OR (0 AND c > 0)", "c", Held),
        ("0 AND c > 0", "c", Held),
        ("1 OR c", "c", Held),
        ("c AND 0", "c", Held),
        ("CASE WHEN 0 THEN c END", "c", Held),
        ("coalesce(1, c)", "c", Held),
        ("iif(1, 2, c)", "c", Held),
        // A name the text does not spell as a column is no question of the probe.
        ("b <> 'c'", "c", CannotSay),
        ("'oid' > 0", "oid", CannotSay),
        ("1 > 0", "b", CannotSay),
        // A name qualified by a table, by any table, is read in a scope the
        // probe does not hold: the probe's own table and `main` included.
        ("t.b > 0", "b", CannotSay),
        ("main.t.b > 0", "b", CannotSay),
        ("p.b > 0", "b", CannotSay),
        ("main.p.b > 0", "b", CannotSay),
        ("probe.'oid' > 0", "oid", CannotSay),
        ("p.'oid' > 0", "oid", CannotSay),
        ("t.'b' > 0", "b", CannotSay),
        // The rowid's names are plain columns of the probe, which the engine
        // will not drop as such.
        ("oid > 0", "oid", CannotSay),
        ("rowid > 0", "rowid", CannotSay),
        ("_rowid_ > 0", "_rowid_", CannotSay),
        // Texts the engine will not hold.
        ("nosuchfn(b) > 0", "b", CannotSay),
        ("b IN (SELECT 1)", "b", CannotSay),
        ("b IN (SELECT a FROM t)", "a", CannotSay),
        ("b > 0; DROP TABLE x", "b", CannotSay),
        ("b > 'unclosed", "b", CannotSay),
        ("b >", "b", CannotSay),
        ("", "b", CannotSay),
    ] {
        assert_eq!(hold(text, column), expected, "{text:?} / {column}");
    }
}

/// The three holders (a check, an index predicate, an index key) answer alike
/// for every text that any of them takes; the answer is theirs together.
/// Negative: a text only some take (`random()` is refused by an index) is
/// answered by those that take it.
#[test]
fn the_three_holders_agree_over_the_texts_they_take() {
    let holders = |text: &str, list: &str, spare: &str| {
        [
            Holder::Check {
                create: format!("CREATE TABLE p ({list}, CHECK ({text}\n))"),
                before: String::new(),
                after: "\n))".to_owned(),
            },
            Holder::Index(format!("CREATE INDEX i ON p ({spare}) WHERE ({text}\n)")),
            Holder::Index(format!("CREATE INDEX i ON p ((({text}\n)))")),
        ]
    };
    let list = "\"a\", \"b\", \"c\", \"length\", \"nocase\", \"true\", \"spare\"";
    for (text, column) in [
        ("length(b) > 0", "length"),
        ("length(b) > 0", "b"),
        ("CAST(b AS c) > 0", "c"),
        ("(b COLLATE nocase) > 0", "nocase"),
        ("a > 0 OR (0 AND c > 0)", "c"),
        ("coalesce(1, c)", "c"),
        ("true > 0", "true"),
        ("\"c\" > 0", "c"),
        ("a IS NOT NULL AND b > 0", "a"),
    ] {
        let answers: Vec<Option<Hold>> = holders(text, list, "\"spare\"")
            .iter()
            .map(|holder| {
                let db = Connection::open_in_memory().expect("opens");
                let before = match holder {
                    Holder::Check { .. } => {
                        // The text sits after the column list as the probe writes it.
                        let renamed = list.replace(&format!("\"{column}\""), "\"fresh\"");
                        Holder::Check {
                            create: match holder {
                                Holder::Check { create, .. } => create.clone(),
                                Holder::Index(_) => unreachable!("a check"),
                            },
                            before: format!("CREATE TABLE p ({renamed}, CHECK ("),
                            after: "\n))".to_owned(),
                        }
                    }
                    Holder::Index(sql) => Holder::Index(sql.clone()),
                };
                renamed(&db, &before, list, column, "fresh", text)
            })
            .collect();
        assert!(
            answers.iter().all(|a| a.is_some() && *a == answers[0]),
            "{text:?} / {column}: {answers:?}"
        );
    }
    let answers: Vec<Option<Hold>> = holders("random() > 0", list, "\"spare\"")
        .iter()
        .map(|holder| {
            let db = Connection::open_in_memory().expect("opens");
            renamed(&db, holder, list, "length", "fresh", "random() > 0")
        })
        .collect();
    assert_eq!(answers[1], None);
    assert_eq!(answers[2], None);
}

/// What the engine does to a stored text when the column is renamed, pinned: it
/// rewrites exactly the tokens it binds to the column (here to `"fresh"`) and
/// leaves every other byte; a library that does it otherwise fails here, not in
/// a plan. Negative: a name it does not bind is left as it is.
#[test]
fn the_engines_rewrite_of_a_bound_name_is_pinned() {
    for (create, index, rename, stored) in [
        // Bound: a name, the literal's own spelling while a column holds it,
        // a quoted name.
        (
            "CREATE TABLE p (a, \"true\", spare)",
            "CREATE INDEX i ON p (spare) WHERE (true > 0\n)",
            "true",
            "CREATE INDEX i ON p (spare) WHERE (\"fresh\" > 0\n)",
        ),
        (
            "CREATE TABLE p (a, c, spare)",
            "CREATE INDEX i ON p (spare) WHERE (a > 0 OR (0 AND c > 0)\n)",
            "c",
            "CREATE INDEX i ON p (spare) WHERE (a > 0 OR (0 AND \"fresh\" > 0)\n)",
        ),
        (
            "CREATE TABLE p (a, \"c\", spare)",
            "CREATE INDEX i ON p ((((\"c\" + 1)\n)))",
            "c",
            "CREATE INDEX i ON p ((((\"fresh\" + 1)\n)))",
        ),
        // Not bound: a call, a type, a collation are left as written.
        (
            "CREATE TABLE p (a, b, length, spare)",
            "CREATE INDEX i ON p (spare) WHERE (length(b) > 0\n)",
            "length",
            "CREATE INDEX i ON p (spare) WHERE (length(b) > 0\n)",
        ),
        (
            "CREATE TABLE p (a, b, c, spare)",
            "CREATE INDEX i ON p (spare) WHERE (CAST(b AS c) > 0\n)",
            "c",
            "CREATE INDEX i ON p (spare) WHERE (CAST(b AS c) > 0\n)",
        ),
    ] {
        let db = Connection::open_in_memory().expect("opens");
        db.execute_batch(create).expect("made");
        db.execute_batch(index).expect("indexed");
        db.execute_batch(&format!(
            "ALTER TABLE p RENAME COLUMN \"{rename}\" TO \"fresh\""
        ))
        .expect("renamed");
        let rows = db
            .query("SELECT sql FROM sqlite_schema WHERE name = 'i'", &[])
            .expect("reads");
        assert_eq!(rows[0].text(0).expect("text"), stored);
    }
}

/// The question the plan asks. Negative: where the engine cannot say there is
/// no answer, and a column the text does not spell is not asked.
#[test]
fn a_column_is_held_only_where_the_engine_says_so() {
    assert_eq!(holds_column("length(b) > 0", "length"), Some(false));
    assert_eq!(holds_column("length(b) > 0", "B"), Some(true));
    assert_eq!(holds_column("CAST(b AS c) > 0", "c"), Some(false));
    assert_eq!(holds_column("b > 0 -- trailing", "b"), Some(true));
    assert_eq!(holds_column("a > 0 OR (0 AND c > 0)", "c"), Some(true));
    assert_eq!(holds_column("nosuchfn(b) > 0", "b"), None);
    assert_eq!(holds_column("1 > 0", "b"), None);
    assert_eq!(holds_column("t.b > 0", "b"), None);
}
