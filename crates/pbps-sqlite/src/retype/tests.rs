use pbps_dialect::TypeChangeRisk;
use pbps_model::ColumnType;

use super::edited;
use crate::types;

fn ty(text: &str) -> ColumnType {
    text.parse().expect("a type")
}

/// The edit of column `a` from `from` to `to` in `stored`, held to be a retype
/// the risk gate calls safe wherever it is admitted.
fn a(stored: &str, from: &str, to: &str) -> Option<String> {
    let edit = edited(stored, "a", &ty(from), &ty(to));
    if edit.is_some() {
        assert_eq!(
            types::change_risk(&ty(from), &ty(to)),
            TypeChangeRisk::Safe,
            "{from} -> {to}"
        );
    }
    edit
}

#[test]
fn only_the_bytes_of_the_type_change() {
    for (stored, from, to, edit) in [
        (
            "CREATE TABLE t (a varchar(10), b int)",
            "varchar(10)",
            "varchar(20)",
            "CREATE TABLE t (a varchar(20), b int)",
        ),
        // An adopted table's own layout, comments and quoting stay.
        (
            "CREATE TABLE \"t\"(\n  -- kept\n  [A]  VARCHAR (10) /* kept */ DEFAULT 'x', b int)",
            "varchar(10)",
            "text",
            "CREATE TABLE \"t\"(\n  -- kept\n  [A]  text /* kept */ DEFAULT 'x', b int)",
        ),
        // Without the space, `textNOT NULL` is a type `textNOT` and no NOT NULL.
        (
            "CREATE TABLE t (a varchar(10)NOT NULL)",
            "varchar(10)",
            "text",
            "CREATE TABLE t (a text NOT NULL)",
        ),
        (
            "CREATE TABLE t (a decimal(10, 2))",
            "decimal(10,2)",
            "numeric",
            "CREATE TABLE t (a numeric)",
        ),
        // A key of its own that is not `integer`, and `integer` beside another
        // key column: neither is the rowid.
        (
            "CREATE TABLE t (a int PRIMARY KEY)",
            "int",
            "bigint",
            "CREATE TABLE t (a bigint PRIMARY KEY)",
        ),
        (
            "CREATE TABLE t (a integer, b, PRIMARY KEY (a, b))",
            "integer",
            "int",
            "CREATE TABLE t (a int, b, PRIMARY KEY (a, b))",
        ),
    ] {
        assert_eq!(a(stored, from, to).as_deref(), Some(edit), "{stored}");
    }
}

#[test]
fn a_retype_that_could_move_a_value_or_the_text_is_not_an_edit() {
    for (stored, from, to) in [
        // Another affinity, the safe `int` to `numeric` included.
        ("CREATE TABLE t (a text)", "text", "integer"),
        ("CREATE TABLE t (a int)", "int", "numeric"),
        ("CREATE TABLE t (a varchar(10))", "varchar(10)", "blob"),
        // The type decides whether the column is the rowid.
        ("CREATE TABLE t (a int PRIMARY KEY)", "int", "integer"),
        ("CREATE TABLE t (a integer PRIMARY KEY)", "integer", "int"),
        ("CREATE TABLE t (a int, PRIMARY KEY (a))", "int", "integer"),
        // Enforced types, and values computed through the type.
        ("CREATE TABLE t (a int) STRICT", "int", "integer"),
        (
            "CREATE TABLE t (b int, a int AS (b) STORED)",
            "int",
            "bigint",
        ),
        (
            "CREATE TABLE t (b int, a int GENERATED ALWAYS AS (b))",
            "int",
            "bigint",
        ),
        // A type not written as bare words.
        (
            "CREATE TABLE t (a varchar /* c */ (10))",
            "varchar(10)",
            "varchar(20)",
        ),
        (
            "CREATE TABLE t (a \"varchar\"(10))",
            "varchar(10)",
            "varchar(20)",
        ),
        ("CREATE TABLE t (a [int])", "int", "bigint"),
        // The text is not what the plan read it as.
        (
            "CREATE TABLE t (a varchar(30))",
            "varchar(10)",
            "varchar(20)",
        ),
        (
            "CREATE TABLE t (b varchar(10))",
            "varchar(10)",
            "varchar(20)",
        ),
        ("CREATE TABLE t (a)", "untyped", "blob"),
        ("CREATE TABLE t (a blob)", "blob", "untyped"),
        ("CREATE TABLE t (a int)", "int", "int"),
        ("CREATE VIEW t AS SELECT 1", "int", "bigint"),
    ] {
        assert_eq!(a(stored, from, to), None, "{stored}: {from} -> {to}");
    }
}
