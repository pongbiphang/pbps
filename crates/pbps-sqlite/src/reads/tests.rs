use super::*;

use Hold::{CannotSay, Held, NotHeld};
use pbps_dialect::KeptText;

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
        // Every word is a column here, so a double-quoted word is never dangling.
        ("length(b) > 0 AND b <> \"zz\"", "length", NotHeld),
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
                controlled: String::new(),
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
                        let controlled = list.replace("\"spare\"", "\"control\"");
                        let renamed = controlled.replace(&format!("\"{column}\""), "\"fresh\"");
                        Holder::Check {
                            create: match holder {
                                Holder::Check { create, .. } => create.clone(),
                                Holder::Index(_) => unreachable!("a check"),
                            },
                            controlled: format!("CREATE TABLE p ({controlled}, CHECK ("),
                            before: format!("CREATE TABLE p ({renamed}, CHECK ("),
                            after: "\n))".to_owned(),
                        }
                    }
                    Holder::Index(sql) => Holder::Index(sql.clone()),
                };
                renamed(&db, &before, list, ("spare", "control"), (column, "fresh"))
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
            renamed(&db, holder, list, ("spare", "control"), ("length", "fresh"))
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

/// What the bundled engine binds a word of a kept text to over the columns of a
/// state, by the engine itself (DEC-3540.1; every row measured). A word the
/// state has is bound or not by the rename the engine does to it; a word it has
/// not is "not held" where the text still stands over the table (a double-quoted
/// name falls back to a string, a call and a type are no column) and "cannot
/// say" where it does not (a bare name, a backtick or a bracket, a rowid name:
/// a check cannot see the rowid, and the engine refuses to rename or drop a
/// column of that name).
#[test]
fn the_engine_says_what_a_word_binds_over_the_columns_of_a_state() {
    for (text, state, word, expected) in [
        // 1: a rename away from a word the text spells; the string fallback.
        ("\"a\" > 0", &["a", "b"][..], "a", Held),
        ("\"a\" > 0", &["z", "b"], "a", NotHeld),
        // 2 and 5: a column arrives with the name of a double-quoted word.
        (
            "status <> \"blocked\"",
            &["a", "status"],
            "blocked",
            NotHeld,
        ),
        (
            "status <> \"blocked\"",
            &["blocked", "status"],
            "blocked",
            Held,
        ),
        ("status <> \"blocked\"", &["status"], "blocked", NotHeld),
        (
            "status <> \"blocked\"",
            &["status", "blocked"],
            "blocked",
            Held,
        ),
        // 3: a call is no column in either state.
        ("length(b) > 0", &["length", "b"], "length", NotHeld),
        ("length(b) > 0", &["len", "b"], "length", NotHeld),
        // 6: the Boolean literals are captured by a column of that name.
        ("v <> TRUE", &["v"], "true", NotHeld),
        ("v <> TRUE", &["v", "true"], "true", Held),
        ("v <> FALSE", &["v", "false"], "false", Held),
        // 7: a bare name of a column the state does not have cannot be asked.
        ("a > 0", &["a", "b"], "a", Held),
        ("a > 0", &["z", "b"], "a", CannotSay),
        // 8: a swap binds each name in both states.
        ("a > b", &["a", "b"], "a", Held),
        ("a > b", &["b", "a"], "a", Held),
        ("a > b", &["b", "a"], "b", Held),
        // 9: the dropped column.
        ("c > 0", &["a", "c"], "c", Held),
        ("c > 0", &["a"], "c", CannotSay),
        // Backtick and bracket are always names: no such column, no table.
        ("status <> `blocked`", &["status"], "blocked", CannotSay),
        ("status <> [blocked]", &["status"], "blocked", CannotSay),
        (
            "status <> `blocked`",
            &["status", "blocked"],
            "blocked",
            Held,
        ),
        (
            "status <> [blocked]",
            &["status", "blocked"],
            "blocked",
            Held,
        ),
        // A name of the rowid.
        ("oid > 0", &["oid"], "oid", CannotSay),
        ("oid > 0", &["a"], "oid", NotHeld),
        ("rowid > 0", &["rowid"], "rowid", CannotSay),
        ("_rowid_ > 0", &["a"], "_rowid_", NotHeld),
        // The shapes the engine folds: the name is bound where it is a column,
        // and the folding leaves a text over no such column standing.
        ("0 AND c", &["c"], "c", Held),
        ("c AND 0", &["c"], "c", Held),
        ("1 OR c", &["c"], "c", Held),
        ("c * 0 = 0", &["c"], "c", Held),
        ("0 AND c", &[], "c", NotHeld),
        // A qualified name, and a name with no column beside it.
        ("t.a > 0", &["a"], "a", CannotSay),
        (
            "CASE WHEN b > 0 THEN a ELSE 0 END > 0",
            &["b"],
            "a",
            CannotSay,
        ),
        // The rewrite of a dangling double-quoted word is the rename's own, whatever
        // it binds: a plan that adds `length` beside a call keeps its text, and a
        // double-quoted word that IS the column's name is still a binding.
        (
            "length(status) > 0 AND status <> \"blocked\"",
            &["status", "length"][..],
            "length",
            NotHeld,
        ),
        (
            "length(status) > 0 AND status <> \"blocked\"",
            &["status"],
            "length",
            NotHeld,
        ),
        (
            "\"length\" > 0 AND status <> \"blocked\"",
            &["status", "length"],
            "length",
            Held,
        ),
        (
            "a > 0 AND status <> \"blocked\"",
            &["a", "status"],
            "a",
            Held,
        ),
        (
            "CAST(status AS c) > 0 AND status <> \"blocked\"",
            &["status", "c"],
            "c",
            NotHeld,
        ),
        (
            "status COLLATE nocase <> '' AND status <> \"blocked\"",
            &["status", "nocase"],
            "nocase",
            NotHeld,
        ),
        (
            "v <> TRUE AND status <> \"blocked\"",
            &["v", "status", "true"],
            "true",
            Held,
        ),
        (
            "v <> TRUE AND status <> \"blocked\"",
            &["v", "status"],
            "true",
            NotHeld,
        ),
        // Names fold their case as the engine does.
        ("B > 0", &["b"], "b", Held),
        ("b > 0", &["B"], "b", Held),
    ] {
        for kind in [
            KeptText::Check,
            KeptText::IndexPredicate,
            KeptText::IndexKey,
        ] {
            let got = binds(kind, text, state, word);
            // A key refuses a text a check or a predicate takes (a bare rowid
            // name is no key), and then the engine cannot say; it never says
            // something else.
            assert!(
                got == expected || (kind == KeptText::IndexKey && got == CannotSay),
                "{kind:?} {text} over {state:?}: {word}: {got:?}, not {expected:?}"
            );
            if kind != KeptText::IndexKey {
                assert_eq!(got, expected, "{kind:?} {text} over {state:?}: {word}");
            }
        }
    }
}

/// Which moved name a kept text rebinds, and what it binds before and after.
/// Negatives: a name the text does not spell is not asked, a string in single
/// quotes is not spelt, a call stays a call in both states.
#[test]
fn a_kept_text_is_rebound_only_by_a_moved_name_it_spells() {
    use pbps_dialect::Binds::{CannotSay as Cannot, Column, NotColumn};
    let found = |text: &str, before: &[&str], after: &[&str], moved: &[&str]| {
        rebound(KeptText::Check, text, before, after, moved).map(|r| (r.word, r.before, r.after))
    };
    let some = |word: &str, before, after| Some((word.to_owned(), before, after));
    let capture = r#"status <> "blocked""#;
    assert_eq!(
        found(capture, &["status"], &["status", "blocked"], &["blocked"]),
        some("blocked", NotColumn, Column)
    );
    assert_eq!(
        found(
            capture,
            &["a", "status"],
            &["blocked", "status"],
            &["a", "blocked"]
        ),
        some("blocked", NotColumn, Column)
    );
    assert_eq!(
        found("v <> TRUE", &["v"], &["v", "true"], &["true"]),
        some("true", NotColumn, Column)
    );
    assert_eq!(
        found("a > b", &["a", "b"], &["b", "a"], &["a", "b"]),
        some("a", Column, Column)
    );
    assert_eq!(
        found("a > 0", &["a", "b"], &["z", "b"], &["a", "z"]),
        some("a", Column, Cannot)
    );
    // The name is folded as the engine folds it: another case of the word the
    // text spells is the same word, in the text and in the state.
    assert_eq!(
        found(capture, &["status"], &["status", "Blocked"], &["Blocked"]),
        some("Blocked", NotColumn, Column)
    );
    assert_eq!(
        found(
            capture,
            &["a", "status"],
            &["BLOCKED", "status"],
            &["a", "BLOCKED"]
        ),
        some("BLOCKED", NotColumn, Column)
    );
    // Negative: a moved name the text does not spell.
    assert_eq!(found(capture, &["status"], &["status", "x"], &["x"]), None);
    // Negative: a string in single quotes is no word.
    assert_eq!(
        found(
            "status <> 'blocked'",
            &["status"],
            &["status", "blocked"],
            &["blocked"]
        ),
        None
    );
    // Negative: a call is bound to no column in either state.
    assert_eq!(
        found(
            "length(b) > 0",
            &["length", "b"],
            &["len", "b"],
            &["length", "len"]
        ),
        None
    );
    // Negative: a name that moves and a word that binds the same in both
    // states, because it is no column in either.
    assert_eq!(found(capture, &["status"], &["status"], &["blocked"]), None);
}

/// What a rename does to a kept text, measured on the bundled engine
/// (DEC-3540.1): it rewrites a word it binds to the renamed column, and it
/// writes a double-quoted word that no column of the table binds in single
/// quotes, whichever column is renamed, so it keeps a string a string. An
/// `ADD COLUMN` leaves the text alone, and the word is then a column.
#[test]
fn a_rename_keeps_a_dangling_double_quoted_word_a_string_and_an_add_does_not() {
    let stored = |create: &str, alter: &str| {
        let db = Connection::open_in_memory().expect("memory");
        db.execute_batch(create).expect("created");
        db.execute_batch(alter).expect("altered");
        let rows = db
            .query("SELECT sql FROM sqlite_schema WHERE type = 'table'", &[])
            .expect("read");
        rows.first().unwrap().text(0).unwrap().to_owned()
    };
    let create = "CREATE TABLE t(a integer, status text, CHECK (status <> \"blocked\"))";
    for to in ["blocked", "z"] {
        assert_eq!(
            stored(create, &format!("ALTER TABLE t RENAME COLUMN a TO {to}")),
            format!("CREATE TABLE t({to} integer, status text, CHECK (status <> 'blocked'))"),
            "{to}"
        );
    }
    // A drop of another column rewrites it too; a rename of the table does not.
    let wide = "CREATE TABLE t(a integer, status text, c text, CHECK (status <> \"blocked\"))";
    assert_eq!(
        stored(wide, "ALTER TABLE t DROP COLUMN c"),
        "CREATE TABLE t(a integer, status text, CHECK (status <> 'blocked'))"
    );
    assert!(stored(wide, "ALTER TABLE t RENAME TO u").contains("CHECK (status <> \"blocked\")"));
    // Negative: an added column leaves the text, and the word now binds to it.
    assert_eq!(
        stored(create, "ALTER TABLE t ADD COLUMN blocked text"),
        "CREATE TABLE t(a integer, status text, blocked text, CHECK (status <> \"blocked\"))"
    );
    // A word the renamed column is bound by is rewritten.
    assert_eq!(
        stored(
            "CREATE TABLE t(a integer, CHECK (\"a\" > 0))",
            "ALTER TABLE t RENAME COLUMN a TO z"
        ),
        "CREATE TABLE t(z integer, CHECK (\"z\" > 0))"
    );
}

/// Why the probe compares with a control (DEC-3540.1): the unrelated rewrite of a
/// rename is complete after one rename of a column no text reads, in each of the
/// three holders, so what a second rename changes is the bytes of the new name
/// and nothing else.
#[test]
fn a_rename_of_a_column_no_text_reads_is_the_whole_unrelated_rewrite() {
    for text in [
        "length(status) > 0 AND status <> \"blocked\"",
        "status <> \"blocked\" AND status <> \"other\" AND CAST(status AS c) > 0",
        "status <> \"blocked\" AND status COLLATE nocase <> ''",
        "status <> \"blocked\" AND TRUE",
    ] {
        for (create, object) in [
            (
                format!("CREATE TABLE p (status, length, spare, CHECK ({text}\n))"),
                "p",
            ),
            (
                format!(
                    "CREATE TABLE p (status, length, spare); \
                     CREATE INDEX i ON p (spare) WHERE ({text}\n)"
                ),
                "i",
            ),
            (
                format!(
                    "CREATE TABLE p (status, length, spare); \
                     CREATE INDEX i ON p ((({text}\n)))"
                ),
                "i",
            ),
        ] {
            let db = Connection::open_in_memory().expect("memory");
            db.execute_batch(&create).expect("created");
            let stored = || {
                let rows = db
                    .query(
                        &format!("SELECT sql FROM sqlite_schema WHERE name = '{object}'"),
                        &[],
                    )
                    .expect("read");
                rows.first().unwrap().text(0).unwrap().to_owned()
            };
            db.execute_batch("ALTER TABLE p RENAME COLUMN spare TO c1")
                .expect("first");
            let once = stored();
            db.execute_batch("ALTER TABLE p RENAME COLUMN c1 TO c2")
                .expect("second");
            assert_eq!(once.replace("c1", "c2"), stored(), "{create}");
        }
    }
}

/// A text is held as what it is (DEC-3540.1): a check takes a call an index
/// refuses (`random()`, a clock), and the answer for it is the check's alone.
/// Negatives: the index kinds refuse that text, so the engine cannot say there
/// (a kept index cannot hold it, so no plan meets that row); a double-quoted
/// word that is the column's own name is still a binding in a check.
#[test]
fn a_text_is_asked_of_the_holder_of_its_kind() {
    use KeptText::{Check, IndexKey, IndexPredicate};
    for (kind, text, state, word, expected) in [
        (
            Check,
            "length(b) > 0 AND random() IS NOT NULL",
            &["b", "length"][..],
            "length",
            NotHeld,
        ),
        (
            Check,
            "length(b) > 0 AND random() IS NOT NULL",
            &["b"],
            "length",
            NotHeld,
        ),
        (
            Check,
            "\"length\" > 0 AND random() IS NOT NULL",
            &["b", "length"],
            "length",
            Held,
        ),
        (
            Check,
            "length(b) > 0 AND b < current_timestamp",
            &["b"],
            "length",
            NotHeld,
        ),
        (
            Check,
            "length(b) > 0 AND b <> \"zz\" AND random() IS NOT NULL",
            &["b", "length"],
            "length",
            NotHeld,
        ),
        (
            IndexPredicate,
            "length(b) > 0 AND random() IS NOT NULL",
            &["b"],
            "length",
            CannotSay,
        ),
        (
            IndexKey,
            "length(b) > 0 AND random() IS NOT NULL",
            &["b"],
            "length",
            CannotSay,
        ),
        (IndexPredicate, "length(b) > 0", &["b"], "length", NotHeld),
        (
            IndexKey,
            "length(b) + 1",
            &["b", "length"],
            "length",
            NotHeld,
        ),
    ] {
        assert_eq!(
            binds(kind, text, state, word),
            expected,
            "{kind:?} {text} over {state:?}: {word}"
        );
    }
    // The merged probe keeps its three holders; the one that takes the text
    // answers, and `length` is only a call in it.
    assert_eq!(
        holds_column("length(b) > 0 AND random() IS NOT NULL", "length"),
        Some(false)
    );
}

/// A rowid name that is no column of a state is "not a column" there, as the
/// engine reads it for the state; no verdict needs more (DEC-3540.1). A moved
/// name is a column in at least one of the two states, so every shape of a plan
/// that moves `oid`, `rowid` or `_rowid_` beside a kept text that spells it is
/// refused, for a check and a predicate. Negative: a plan that moves another
/// name is not.
#[test]
fn a_rowid_name_that_a_plan_moves_is_refused_whatever_the_state_it_is_no_column_in() {
    use KeptText::{Check, IndexPredicate};
    for name in ["oid", "rowid", "_rowid_"] {
        let text = format!("{name} > 0");
        for kind in [Check, IndexPredicate] {
            for (shape, before, after, moved) in [
                ("add", &["a"][..], &["a", name][..], &[name][..]),
                ("rename from", &[name, "a"], &["x", "a"], &[name, "x"]),
                ("rename to", &["x", "a"], &[name, "a"], &["x", name]),
                ("swap", &[name, "x"], &["x", name], &[name, "x"]),
            ] {
                let found = rebound(kind, &text, before, after, moved);
                assert!(found.is_some(), "{kind:?} {text} {shape}");
            }
            assert_eq!(rebound(kind, &text, &["a"], &["a", "z"], &["z"]), None);
        }
    }
}

/// A kept text is read once for the names it spells, whatever the number of
/// names a plan moves (DEC-3540.1): counted, not timed, as the engine's own
/// probes are counted elsewhere. Negative: a moved name the text does not spell
/// is still not asked, and the one it spells is.
#[test]
fn a_kept_text_is_read_once_however_many_names_a_plan_moves() {
    use crate::catalog::text::SPELLED;
    let names: Vec<String> = (0..50).map(|i| format!("n{i}")).collect();
    let mut moved: Vec<&str> = names.iter().map(String::as_str).collect();
    let text = "length(b) > 0 AND b <> \"blocked\"";
    let before = SPELLED.with(std::cell::Cell::get);
    assert_eq!(rebound(KeptText::Check, text, &["b"], &["b"], &moved), None);
    assert_eq!(SPELLED.with(std::cell::Cell::get) - before, 1);
    moved.push("blocked");
    let found = rebound(KeptText::Check, text, &["b"], &["b", "blocked"], &moved);
    assert_eq!(found.map(|r| r.word), Some("blocked".to_owned()));
}
