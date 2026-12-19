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
        // What the compile of a SELECT folds away, the drop does not.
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
/// answered by those that take it, and a text none takes is "cannot say".
#[test]
fn the_three_holders_agree_over_the_texts_they_take() {
    let make = |holder: usize, text: &str| {
        let list = "\"a\", \"b\", \"c\", \"length\", \"nocase\", \"spare\"";
        [
            format!("CREATE TABLE p ({list}, CHECK ({text}\n))"),
            format!("CREATE TABLE p ({list}); CREATE INDEX i ON p (\"spare\") WHERE ({text}\n)"),
            format!("CREATE TABLE p ({list}); CREATE INDEX i ON p ((({text}\n)))"),
        ][holder]
            .clone()
    };
    for (text, column) in [
        ("length(b) > 0", "length"),
        ("length(b) > 0", "b"),
        ("CAST(b AS c) > 0", "c"),
        ("(b COLLATE nocase) > 0", "nocase"),
        ("a > 0 OR (0 AND c > 0)", "c"),
        ("coalesce(1, c)", "c"),
        ("CASE WHEN 0 THEN c END", "c"),
        ("\"c\" > 0", "c"),
        ("a IS NOT NULL AND b > 0", "a"),
    ] {
        let answers: Vec<Option<Hold>> = (0..3)
            .map(|holder| {
                let db = Connection::open_in_memory().expect("opens");
                dropped(&db, &make(holder, text), column)
            })
            .collect();
        assert!(
            answers.iter().all(|a| a.is_some() && *a == answers[0]),
            "{text:?} / {column}: {answers:?}"
        );
    }
    let db = Connection::open_in_memory().expect("opens");
    assert_eq!(
        dropped(&db, &make(0, "random() > 0"), "length"),
        Some(NotHeld)
    );
    assert_eq!(dropped(&db, &make(1, "random() > 0"), "length"), None);
    assert_eq!(dropped(&db, &make(2, "random() > 0"), "length"), None);
}

/// The engine's words for a drop that leaves a text naming the column, pinned:
/// a library that words them otherwise fails here, not in a plan. Negative: the
/// words of another refusal are no answer.
#[test]
fn the_engines_words_for_a_held_column_are_pinned() {
    for (create, column, words) in [
        (
            "CREATE TABLE p (a, c, spare, CHECK (a > 0 OR (0 AND c > 0)))",
            "c",
            "error in table p after drop column: no such column: c",
        ),
        (
            "CREATE TABLE p (a, c, spare); CREATE INDEX i ON p (spare) WHERE (c > 0)",
            "c",
            "error in index i after drop column: no such column: c",
        ),
        (
            "CREATE TABLE p (a, c, spare); CREATE INDEX i ON p (((c + 1)))",
            "c",
            "error in index i after drop column: no such column: c",
        ),
        (
            "CREATE TABLE p (\"c\", spare, CHECK (\"c\" > 0))",
            "c",
            "error in table p after drop column: no such column: \"c\" - should this be a string literal in single-quotes?",
        ),
    ] {
        let db = Connection::open_in_memory().expect("opens");
        db.execute_batch(create).expect("made");
        let said = db
            .execute_batch(&format!("ALTER TABLE p DROP COLUMN {column}"))
            .expect_err("refused")
            .to_string();
        assert_eq!(said, words);
        assert!(names_it(&said, column), "{said}");
    }
    let db = Connection::open_in_memory().expect("opens");
    db.execute_batch("CREATE TABLE p (oid, spare, CHECK (oid > 0))")
        .expect("made");
    let said = db
        .execute_batch("ALTER TABLE p DROP COLUMN oid")
        .expect_err("refused")
        .to_string();
    assert_eq!(said, "cannot drop rowid alias: oid");
    assert!(!names_it(&said, "oid"));
    assert!(!names_it(
        "error in table p after drop column: no such column: d",
        "c"
    ));
    assert!(!names_it(
        "error in view v after drop column: no such column: c",
        "c"
    ));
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
