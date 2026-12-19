use super::*;

fn read(text: &str) -> Reads {
    columns_read(text)
}

fn of(names: &[&str]) -> Reads {
    Reads::Columns(names.iter().map(|n| (*n).to_owned()).collect())
}

/// What the bundled engine says each text reads, measured (SQLite 3.54.1): the
/// columns it reads, nothing (a constant), or that it cannot say. A name spelt
/// like a call, a type, a collation or a string is no read.
#[test]
fn the_engine_says_which_columns_a_text_reads() {
    for (text, expected) in [
        ("b > 0", of(&["b"])),
        ("(b + 1)", of(&["b"])),
        ("a IS NOT NULL AND b > 0", of(&["a", "b"])),
        ("CASE WHEN b > 0 THEN a ELSE 0 END > 0", of(&["a", "b"])),
        ("b NOT IN (1, 2)", of(&["b"])),
        // Spelt like a name, read as none.
        ("length(b) > 0", of(&["b"])),
        ("\"length\"(b) > 0", of(&["b"])),
        ("b <> 'c'", of(&["b"])),
        ("CAST(b AS c) > 0", of(&["b"])),
        ("(CAST(b AS c))", of(&["b"])),
        ("(b COLLATE nocase) > 0", of(&["b"])),
        ("json_extract(b,'$.c') > 0", of(&["b"])),
        ("b > 1e5", of(&["b"])),
        ("x'CAFE' = b", of(&["b"])),
        ("date('now') > b", of(&["b"])),
        // A name read as a column, however it is quoted.
        ("length > 0", of(&["length"])),
        ("`b` > 0", of(&["b"])),
        ("[b] > 0", of(&["b"])),
        ("\"b\" > 0", of(&["b"])),
        ("B > 0", of(&["b"])),
        ("rowid > 0", of(&["rowid"])),
        // Nothing: a constant is a check that reads no column.
        ("1 > 0", of(&[])),
        ("random() > 0", of(&[])),
        // Cannot say: the engine will not prepare it, so no answer is given
        // and the scan of the text decides (never "reads nothing").
        ("nosuchfn(b) > 0", Reads::CannotSay),
        ("t.b > 0", Reads::CannotSay),
        ("main.t.b > 0", Reads::CannotSay),
        ("t.'b' > 0", Reads::CannotSay),
        ("other.b > 0", Reads::CannotSay),
        ("b IN (SELECT 1)", Reads::CannotSay),
        ("b IN (SELECT a FROM t)", Reads::CannotSay),
        ("b > 0; DROP TABLE x", Reads::CannotSay),
        ("b > 'unclosed", Reads::CannotSay),
        ("b >", Reads::CannotSay),
        ("", Reads::CannotSay),
    ] {
        assert_eq!(read(text), expected, "{text:?}");
    }
}

/// The question the plan asks: does the text read this column. Negative: a text
/// the engine cannot answer gives no answer, and a comment's last line is closed.
#[test]
fn a_column_is_read_only_where_the_engine_says_so() {
    assert_eq!(reads_column("length(b) > 0", "length"), Some(false));
    assert_eq!(reads_column("length(b) > 0", "B"), Some(true));
    assert_eq!(reads_column("CAST(b AS c) > 0", "c"), Some(false));
    assert_eq!(reads_column("b > 0 -- trailing", "b"), Some(true));
    assert_eq!(reads_column("nosuchfn(b) > 0", "b"), None);
    assert_eq!(reads_column("1 > 0", "b"), Some(false));
}
