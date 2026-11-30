//! The port held to the engine it was taken from. `sqlite3_complete` cannot be
//! called (see the module documentation), so what is asked of the library is
//! what the rule is for: a statement the port calls complete creates the
//! trigger, and one it calls incomplete is refused.

use super::*;
use crate::tests::Fresh;

const TABLES: &str = "CREATE TABLE t(a, b); CREATE TABLE u(a, b);";

/// Whether the engine takes `sql` as one statement that makes a trigger, in a
/// database that holds the tables it needs. One statement: `execute` refuses a
/// text that holds a second one.
fn creates(sql: &str) -> bool {
    let mut fresh = Fresh::memory();
    let c = fresh.connection();
    c.execute_batch(TABLES).expect("tables");
    if c.execute(sql, &[]).is_err() {
        return false;
    }
    c.query(
        "SELECT count(*) FROM sqlite_schema WHERE type = 'trigger'",
        &[],
    )
    .expect("count")[0]
        .integer(0)
        .expect("integer")
        == 1
}

#[test]
fn a_trigger_the_port_calls_complete_is_created_and_one_it_calls_incomplete_is_refused() {
    let complete = [
        "CREATE TRIGGER g AFTER INSERT ON t BEGIN SELECT 1; END;",
        // The design's measurement: a body of several statements, one ending in
        // `CASE ... END`.
        "CREATE TRIGGER g AFTER INSERT ON t BEGIN UPDATE t SET a = 1; \
         SELECT CASE WHEN 1 THEN 2 END; END;",
        "CREATE TRIGGER g AFTER INSERT ON t BEGIN SELECT CASE WHEN 1 THEN 2 END; END;",
        "CREATE TRIGGER g AFTER UPDATE OF a, b ON t FOR EACH ROW WHEN new.a > 0 \
         BEGIN DELETE FROM u WHERE a = old.a; INSERT INTO u VALUES (new.a, 'END;'); END;",
        // `END`, `;` and `BEGIN` inside strings, names and comments are none.
        "CREATE TRIGGER g AFTER INSERT ON t BEGIN SELECT ';END;'; END;",
        "CREATE TRIGGER g AFTER INSERT ON t BEGIN SELECT \";END;\", [;end;], `;end;` FROM u; END;",
        "CREATE TRIGGER g AFTER INSERT ON t BEGIN /* ;END; */ SELECT 1; -- ;END;\n END;",
        "CREATE TRIGGER g AFTER INSERT ON t BEGIN SELECT 1;\n/* a */\nEND /* b */ ;",
        "create trigger \"end\" after insert on t begin select 1 ; end ;",
        // A column whose name continues past `end`, and one named `end` quoted.
        "CREATE TRIGGER g AFTER INSERT ON t BEGIN SELECT 1 AS ending, 2 AS \"end\"; END;",
        // `END` of a CASE followed by more of the statement.
        "CREATE TRIGGER g AFTER INSERT ON t BEGIN SELECT CASE 1 WHEN 1 THEN 2 END + 1; END;",
    ];
    for sql in complete {
        assert!(is_complete(sql), "{sql}");
        assert!(is_one_statement(sql), "{sql}");
        assert!(creates(sql), "{sql}");
    }
    let incomplete = [
        // The design's measurements.
        "CREATE TRIGGER g AFTER INSERT ON t BEGIN SELECT 1;",
        "CREATE TRIGGER g AFTER INSERT ON t BEGIN SELECT CASE WHEN 1 THEN 2 END;",
        "CREATE TRIGGER g AFTER INSERT ON t BEGIN UPDATE t SET a = 1; \
         SELECT CASE WHEN 1 THEN 2 END;",
        // The `;` of a body's statement is not the end.
        "CREATE TRIGGER g AFTER INSERT ON t BEGIN SELECT 1; SELECT 2;",
        // An `END` in a string or a comment closes nothing.
        "CREATE TRIGGER g AFTER INSERT ON t BEGIN SELECT 1; SELECT 'END';",
        "CREATE TRIGGER g AFTER INSERT ON t BEGIN SELECT 1; /* END */;",
        // The `;` after `END` is missing a body `;` before it.
        "CREATE TRIGGER g AFTER INSERT ON t BEGIN SELECT 1 END;",
        "CREATE TRIGGER g AFTER INSERT ON t BEGIN",
    ];
    for sql in incomplete {
        assert!(!is_complete(sql), "{sql}");
        assert!(!is_one_statement(sql), "{sql}");
        assert!(!creates(sql), "{sql}");
    }
}

/// The rule says where the first statement ends: what follows it, even a
/// trigger's `END;` a second time, is not part of the one statement.
#[test]
fn a_complete_statement_that_does_not_end_the_text_is_not_one_statement() {
    for sql in [
        "CREATE TRIGGER g AFTER INSERT ON t BEGIN SELECT 1; END; DELETE FROM u;",
        "CREATE TRIGGER g AFTER INSERT ON t BEGIN SELECT 1; END; DELETE FROM u; END;",
        "CREATE TRIGGER g AFTER INSERT ON t BEGIN SELECT 1; END;;",
        "CREATE TRIGGER g AFTER INSERT ON t BEGIN SELECT 1; END; -- c\n",
        "CREATE TRIGGER g AFTER INSERT ON t BEGIN SELECT 1; END; ",
    ] {
        assert!(!is_one_statement(sql), "{sql:?}");
    }
    // The engine runs a second statement there, so it is not one to it either.
    assert!(!creates(
        "CREATE TRIGGER g AFTER INSERT ON t BEGIN SELECT 1; END; DELETE FROM u;"
    ));
}

/// A `--` comment with no line end after it ends the text in the state it
/// follows (#3159). The answers are `sqlite3_complete`'s, asked through
/// Python's `complete_statement` (3.46.1 and 3.53.1 agree); the bundled library
/// cannot be asked (see the module documentation).
#[test]
fn a_line_comment_that_runs_to_the_end_keeps_the_state_it_follows() {
    for (sql, complete) in [
        (
            "CREATE TRIGGER g AFTER INSERT ON t BEGIN SELECT 1; END; -- c",
            true,
        ),
        (
            "CREATE TRIGGER g AFTER INSERT ON t BEGIN SELECT 1; END -- c;",
            false,
        ),
        ("SELECT 1; -- c", true),
        ("; -- c", true),
        ("SELECT 1 -- c", false),
        ("-- c", false),
        (
            "CREATE TRIGGER g AFTER INSERT ON t BEGIN SELECT 1; -- c",
            false,
        ),
        // Negative: a `/*` left open completes nothing, whatever it follows.
        (
            "CREATE TRIGGER g AFTER INSERT ON t BEGIN SELECT 1; END; /* c",
            false,
        ),
        ("SELECT 1; /* c", false),
    ] {
        assert_eq!(is_complete(sql), complete, "{sql}");
    }
    // What `validate` asks is unchanged: the statement ends at its `;`, and a
    // comment after it is something after it.
    assert!(!is_one_statement(
        "CREATE TRIGGER g AFTER INSERT ON t BEGIN SELECT 1; END; -- c"
    ));
}

#[test]
fn an_open_comment_string_or_name_is_incomplete() {
    for sql in [
        "CREATE TRIGGER g AFTER INSERT ON t BEGIN SELECT 1; END; /* c",
        "CREATE TRIGGER g AFTER INSERT ON t BEGIN SELECT 1; END; 'c",
        "SELECT 1; \"c",
        "SELECT 1; [c",
        "SELECT 1; `c",
    ] {
        assert!(!is_complete(sql), "{sql}");
    }
    // Negative: the same endings, closed.
    for sql in [
        "CREATE TRIGGER g AFTER INSERT ON t BEGIN SELECT 1; END; -- c\n",
        "CREATE TRIGGER g AFTER INSERT ON t BEGIN SELECT 1; END; /* c */",
        "SELECT 1; /*/ */",
    ] {
        assert!(is_complete(sql), "{sql}");
    }
}

/// Only a trigger waits for `;END;`: every other statement ends at its `;`.
#[test]
fn another_statement_ends_at_its_semicolon() {
    for sql in [
        "CREATE TABLE x(a);",
        "SELECT 1;",
        "EXPLAIN SELECT 1;",
        "CREATE TEMP TABLE x(a);",
        ";",
    ] {
        assert!(is_complete(sql), "{sql}");
    }
    for sql in [
        "",
        "  \n",
        "-- c\n",
        "SELECT 1",
        "CREATE TABLE x(a)",
        // The trigger keywords, wherever `complete.c` looks for them.
        "CREATE TRIGGER g AFTER INSERT ON t BEGIN SELECT 1;",
        "CREATE TEMP TRIGGER g AFTER INSERT ON t BEGIN SELECT 1;",
        "CREATE TEMPORARY TRIGGER g AFTER INSERT ON t BEGIN SELECT 1;",
        "EXPLAIN CREATE TRIGGER g AFTER INSERT ON t BEGIN SELECT 1;",
    ] {
        assert!(!is_complete(sql), "{sql:?}");
    }
}

/// A C string ends at its NUL, so text after one is never complete at the end.
#[test]
fn a_nul_ends_the_text() {
    assert!(is_complete("SELECT 1;\0'"));
    assert!(!is_one_statement("SELECT 1;\0"));
    assert!(!is_one_statement(
        "CREATE TRIGGER g AFTER INSERT ON t BEGIN SELECT 1;\0 END;"
    ));
}
