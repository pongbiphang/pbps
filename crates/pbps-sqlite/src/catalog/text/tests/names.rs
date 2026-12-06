//! The name scan reads what SQLite's tokenizer reads, and nothing else: each
//! spelling is made a check on the engine, which is asked whether `DROP COLUMN`
//! of the column is refused, and the scan must say the same, both ways
//! (DEC-3272.1). Measured on 3.46.1.

use super::super::{Strings, names};
use crate::tests::Fresh;

const FEFF: char = '\u{feff}';

fn same(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

/// Whether the engine takes `CHECK (expr)` over a table with the column `column`
/// and then refuses to drop the column; `None` where it refuses the table.
fn engine_refuses_the_drop(column: &str, expr: &str) -> Option<bool> {
    let mut fresh = Fresh::memory();
    let c = fresh.connection();
    c.execute_batch(&format!(
        "CREATE TABLE t(a integer, {column} integer, CONSTRAINT k CHECK (a <> 0 OR {expr} IS NULL))"
    ))
    .ok()?;
    Some(
        c.execute_batch(&format!("ALTER TABLE t DROP COLUMN {column}"))
            .is_err(),
    )
}

#[test]
fn the_scan_agrees_with_the_engine_on_every_spelling_both_ways() {
    let cases: Vec<(String, &str)> = vec![
        // A bare word, a quoted name, in each quoting.
        ("b".into(), "b"),
        ("[b]".into(), "b"),
        ("`b`".into(), "b"),
        ("\"b\"".into(), "b"),
        ("t.b".into(), "b"),
        ("t.\"b\"".into(), "b"),
        // A string after a dot is the column; anywhere else it is a string.
        ("t.'b'".into(), "b"),
        ("main.t.'b'".into(), "b"),
        ("t . /* c */ 'b'".into(), "b"),
        ("'b'".into(), "b"),
        ("'t.b'".into(), "b"),
        ("'x' || 'b'".into(), "b"),
        // U+FEFF where a token starts is white space; inside a word it is part of it.
        (format!("t.{FEFF}b"), "b"),
        (format!("{FEFF}b"), "b"),
        (format!("t.{FEFF}'b'"), "b"),
        (format!("t.{FEFF}\"b\""), "b"),
        (format!("b{FEFF}"), "b"),
        (format!("a{FEFF}b"), "b"),
        // A blob literal's prefix is no name; `x` alone is.
        ("x'CAFE'".into(), "x"),
        ("X'cafe'".into(), "x"),
        (format!("{FEFF}x'CA'"), "x"),
        ("x".into(), "x"),
        ("x || 'CA'".into(), "x"),
        ("ax'CA'".into(), "x"),
        ("t.x".into(), "x"),
        // A number is one token, whatever letters and dots it holds.
        ("1e5".into(), "e5"),
        ("1.e5".into(), "e5"),
        ("0x1F".into(), "x1F"),
        ("1e5".into(), "b"),
        ("1b".into(), "b"),
        (".5b".into(), "b"),
        ("1_b".into(), "b"),
        // Comments and variables.
        ("/* b */ 1".into(), "b"),
        ("-- b\n1".into(), "b"),
        ("1 /* /* b */".into(), "b"),
        (":b".into(), "b"),
        ("@b".into(), "b"),
        ("$b".into(), "b"),
        ("?".into(), "b"),
    ];
    for (expr, column) in cases {
        // The column is declared as the scan will be asked for it.
        let engine = engine_refuses_the_drop(column, &expr);
        let reads = engine == Some(true);
        assert_eq!(
            names(&expr, column, same, Strings::AfterDot),
            reads,
            "{expr:?} over {column}: the engine says {engine:?}"
        );
    }
}

#[test]
fn a_string_is_a_name_only_where_the_strings_mode_says() {
    for (text, never, after_dot, always) in [
        ("t.'b'", false, true, true),
        ("a <> 'b'", false, false, true),
        ("b", true, true, true),
        ("x'b'", false, false, false),
        // Negative: a string that does not spell the name is never one.
        ("t.'bb'", false, false, false),
    ] {
        let read = |strings| names(text, "b", same, strings);
        assert_eq!(
            [
                read(Strings::Never),
                read(Strings::AfterDot),
                read(Strings::Always)
            ],
            [never, after_dot, always],
            "{text}"
        );
    }
}

#[test]
fn text_the_tokenizer_cannot_read_may_name_anything() {
    for text in ["a <> 'b", "a /* b", "a \"b"] {
        assert!(names(text, "zz", same, Strings::Never), "{text}");
    }
    // Negative: closed, the same text names only what it holds.
    assert!(!names("a <> 'b' /* c */", "zz", same, Strings::Always));
}

/// What may stand between a qualifier's dot and the name is what the engine
/// skips between tokens, and nothing else: asked of it, for characters the scan
/// could be given, of a quoted string and of a bare word. U+FEFF is white space
/// there, and a part of a name inside one.
#[test]
fn only_what_sqlite_skips_between_tokens_may_stand_between_a_dot_and_a_name() {
    for c in [
        '\t', '\n', '\u{b}', '\u{c}', '\r', ' ', '\u{a0}', '\u{85}', '\u{1680}', '\u{2003}',
        '\u{200b}', '\u{2028}', '\u{3000}', FEFF, '\u{fffe}', 'x',
    ] {
        for spelling in [format!("t.{c}'b'"), format!("t.{c}b")] {
            let strings = if spelling.contains('\'') {
                Strings::AfterDot
            } else {
                Strings::Never
            };
            let engine = engine_refuses_the_drop("b", &spelling);
            // A character that does not separate leaves text the engine refuses.
            assert_eq!(
                engine == Some(true),
                crate::lexis::is_token_space(c),
                "{spelling:?}"
            );
            // Text the engine refuses is no definition, so the scan is not asked.
            if let Some(refused) = engine {
                assert_eq!(
                    names(&spelling, "b", same, strings),
                    refused,
                    "{spelling:?}"
                );
            }
        }
    }
}

/// U+FEFF inside a name is part of it, and ends no token.
#[test]
fn a_feff_inside_a_name_is_part_of_it() {
    // The quoted run and the column are one name with it, and are not `b`.
    assert!(!names(
        &format!("t.'{FEFF}b'"),
        "b",
        same,
        Strings::AfterDot
    ));
    assert!(names(
        &format!("t.'{FEFF}b'"),
        &format!("{FEFF}b"),
        same,
        Strings::AfterDot
    ));
    assert_eq!(
        engine_refuses_the_drop(&format!("\"{FEFF}b\""), &format!("t.'{FEFF}b'")),
        Some(true)
    );
    // Negative: at the end of a word it is not a gap before a string.
    assert!(!names(&format!("x{FEFF}'b'"), "b", same, Strings::AfterDot));
    assert!(!names(&format!("a{FEFF}b"), "b", same, Strings::Never));
}
