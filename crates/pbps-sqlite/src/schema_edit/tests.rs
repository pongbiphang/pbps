use pbps_db::sqlite::{Connection, OpenMode};
use pbps_dialect::Statement;
use pbps_model::{ColumnName, ColumnType, StoredRetype, TableName, UidKind};

use super::*;
use crate::tests::Fresh;

const STORED: &str = "CREATE TABLE t (a varchar(10) NOT NULL, b int CHECK (b > 0))";

fn retype(column: &str, from: &str, to: &str) -> StoredRetype {
    StoredRetype {
        uid: pbps_model::Uid::derived(UidKind::Column, column, 0),
        column: ColumnName::from(column.to_owned()),
        from: from.parse::<ColumnType>().expect("a type"),
        to: to.parse::<ColumnType>().expect("a type"),
    }
}

fn name() -> TableName {
    TableName::new("main", "t")
}

/// The edit of one table.
fn one(
    name: &TableName,
    stored: &str,
    columns: &[StoredRetype],
) -> Result<Vec<Statement>, DialectError> {
    statements(&[Edit {
        name,
        stored,
        columns,
    }])
}

fn edit() -> Vec<Statement> {
    one(
        &name(),
        STORED,
        &[
            retype("a", "varchar(10)", "text"),
            retype("b", "int", "bigint"),
        ],
    )
    .expect("admitted")
}

fn filled(db: &mut Fresh) {
    db.connection()
        .execute_batch(
            &[
                STORED,
                "; CREATE INDEX t_a ON t (a); CREATE TABLE log (a); \
             CREATE TRIGGER t_in AFTER INSERT ON t BEGIN INSERT INTO log VALUES (new.a); END; \
             INSERT INTO t (rowid, a, b) VALUES (7, 'x', 1), (3, 'y', 2)",
            ]
            .concat(),
        )
        .expect("filled");
}

/// Runs the statements as apply does: each after its check, in one transaction,
/// the switch turned off however it ends.
fn run(c: &Connection, statements: &[Statement]) -> Result<(), String> {
    c.execute_batch("BEGIN IMMEDIATE").expect("begins");
    let ran = statements.iter().try_for_each(|statement| {
        if let Some(check) = &statement.schema_edit {
            precheck(c, check).map_err(|e| e.to_string())?;
        }
        c.execute_batch(&statement.sql).map_err(|e| e.to_string())
    });
    c.execute_batch(if ran.is_ok() { "COMMIT" } else { "ROLLBACK" })
        .expect("ends");
    reset(c).expect("reset");
    ran
}

fn read(c: &Connection, sql: &str) -> Vec<String> {
    c.query(sql, &[])
        .expect(sql)
        .iter()
        .map(|row| {
            row.text(0)
                .map(str::to_owned)
                .unwrap_or_else(|_| row.integer(0).expect("text or integer").to_string())
        })
        .collect()
}

// The pragma answers some type words in capitals.
const TYPES: &str = "SELECT lower(type) FROM pragma_table_xinfo('t') ORDER BY cid";
const TEXT: &str = "SELECT sql FROM sqlite_schema WHERE name = 't'";

/// In either journal, a second connection that had read the schema reads the
/// new types: the view made and dropped is what tells it to read again.
#[test]
fn the_edit_retypes_without_writing_a_row_and_other_connections_see_it() {
    for journal in ["delete", "wal"] {
        let mut db = Fresh::file();
        db.connection()
            .execute_batch(&format!("PRAGMA journal_mode = {journal}"))
            .expect("journal");
        filled(&mut db);
        let other = Connection::open(db.path(), OpenMode::ExistingOnly).expect("second");
        assert_eq!(read(&other, TYPES), ["varchar(10)", "int"]);
        let c = db.connection();
        let rows = read(
            c,
            "SELECT rowid || '|' || a || '|' || b FROM t ORDER BY rowid",
        );
        run(c, &edit()).expect("runs");
        for seen in [&*c, &other] {
            assert_eq!(read(seen, TYPES), ["text", "bigint"], "{journal}");
        }
        assert_eq!(
            read(c, TEXT),
            ["CREATE TABLE t (a text NOT NULL, b bigint CHECK (b > 0))"]
        );
        assert_eq!(
            read(
                c,
                "SELECT rowid || '|' || a || '|' || b FROM t ORDER BY rowid"
            ),
            rows
        );
        assert_eq!(read(c, "PRAGMA writable_schema"), ["0"]);
        assert_eq!(read(c, "PRAGMA integrity_check"), ["ok"]);
        assert_eq!(
            read(c, "SELECT a FROM t INDEXED BY t_a WHERE a = 'y'"),
            ["y"]
        );
        c.execute_batch("INSERT INTO t VALUES ('z', 3)")
            .expect("trigger");
        assert!(read(c, "SELECT a FROM log").contains(&"z".to_owned()));
        assert_eq!(
            read(
                c,
                "SELECT count(*) FROM sqlite_schema WHERE name = '__pbps_schema_cookie'"
            ),
            ["0"]
        );
    }
}

/// Each refusal leaves the text, the types and the switch as they were.
#[test]
fn a_statement_whose_check_does_not_hold_is_refused_and_leaves_nothing() {
    for (setup, why) in [
        // The name the edit makes its table under is taken, in any case.
        (
            "CREATE TABLE __PBPS_schema_cookie (x)",
            "view or index named `__pbps_schema_cookie`",
        ),
        (
            "CREATE VIEW __pbps_schema_cookie AS SELECT 1",
            "view or index named `__pbps_schema_cookie`",
        ),
        (
            "CREATE INDEX __pbps_schema_cookie ON log (a)",
            "view or index named `__pbps_schema_cookie`",
        ),
        // The text is not the one planned against.
        (
            "ALTER TABLE t ADD COLUMN c text",
            "not the one the plan was made against",
        ),
        // A row the check refuses, written around it: only the scan finds it.
        (
            "PRAGMA ignore_check_constraints = ON; INSERT INTO t VALUES ('n', -1); \
             PRAGMA ignore_check_constraints = OFF",
            "quick_check",
        ),
    ] {
        let mut db = Fresh::memory();
        filled(&mut db);
        let c = db.connection();
        c.execute_batch(setup).expect(setup);
        let before = (read(c, TEXT), read(c, TYPES));
        let refused = run(c, &edit()).expect_err(setup);
        assert!(refused.contains(why), "{refused}");
        assert_eq!((read(c, TEXT), read(c, TYPES)), before, "{setup}");
        assert_eq!(read(c, "PRAGMA writable_schema"), ["0"], "{setup}");
    }
}

/// Each check, asked where the statement before it did not leave what it
/// expects. A connection that keeps the switch off, as one in defensive mode
/// does, is the first of them.
#[test]
fn a_check_refuses_a_database_the_statements_did_not_leave() {
    let statements = edit();
    let check = |at: usize| statements[at].schema_edit.as_deref().expect("a check");
    let SchemaEditCheck::Confirm(edited) = check(4) else {
        panic!("the last statement is confirmed");
    };
    let confirm = |text: &str| {
        SchemaEditCheck::Confirm(vec![EditedText {
            table: name(),
            text: text.to_owned(),
            types: vec![(
                ColumnName::from("b".to_owned()),
                "bigint".parse().expect("a type"),
            )],
        }])
    };
    let mut db = Fresh::memory();
    filled(&mut db);
    let c = db.connection();
    let said = |check: &SchemaEditCheck| precheck(c, check).expect_err("refused").to_string();

    assert!(said(check(1)).contains("stayed off"), "{}", said(check(1)));
    let unwritten = confirm(&edited[0].text);
    assert!(said(&unwritten).contains("not written as planned"));
    // The text as asked, and a column that is not read as asked.
    let unread = confirm(STORED);
    assert!(said(&unread).contains("`b` is not read as `bigint`"));
    c.execute_batch("PRAGMA writable_schema = ON").expect("on");
    assert!(said(&unread).contains("still on"));
}

#[test]
fn a_plan_that_asks_beyond_the_admission_is_refused_where_it_is_written() {
    for columns in [
        vec![],
        vec![retype("a", "varchar(10)", "blob")],
        vec![retype("a", "varchar(30)", "text")],
        vec![retype("b", "int", "numeric")],
        vec![retype("c", "int", "bigint")],
        // Twice over: the second finds the column already retyped.
        vec![retype("b", "int", "bigint"), retype("b", "int", "bigint")],
    ] {
        assert!(one(&name(), STORED, &columns).is_err(), "{columns:?}");
    }
    let (first, again) = (name(), TableName::new("main", "T"));
    let columns = [retype("b", "int", "bigint")];
    let twice = [&first, &again].map(|name| Edit {
        name,
        stored: STORED,
        columns: &columns,
    });
    let said = statements(&twice).expect_err("twice").to_string();
    assert!(said.contains("twice"), "{said}");
    let elsewhere = TableName::new("temp", "t");
    assert!(one(&elsewhere, STORED, &[retype("b", "int", "bigint")]).is_err());
}

/// Only what shares a view's namespace takes the name the edit makes its view
/// under: a trigger of that name stands beside it, and is left.
#[test]
fn a_trigger_named_like_the_edits_view_does_not_refuse_it() {
    let mut db = Fresh::memory();
    filled(&mut db);
    let c = db.connection();
    c.execute_batch("CREATE TRIGGER __pbps_schema_cookie AFTER DELETE ON t BEGIN SELECT 1; END")
        .expect("trigger");
    run(c, &edit()).expect("runs");
    assert_eq!(read(c, TYPES), ["text", "bigint"]);
    assert_eq!(
        read(
            c,
            "SELECT type FROM sqlite_schema WHERE name = '__pbps_schema_cookie'"
        ),
        ["trigger"]
    );
}

/// The quick check is of the edited table alone, whatever its name: unquoted, a
/// name that starts with a digit would be read as a count of errors, and every
/// table of the file checked.
#[test]
fn the_quick_check_names_the_table_whatever_its_name_is() {
    for table in ["2024 t", "100", "ok", "a'b"] {
        let quoted = format!("\"{table}\"");
        let stored = format!("CREATE TABLE {quoted} (a varchar(10), b int CHECK (b > 0))");
        let statements = one(
            &TableName::new("main", table),
            &stored,
            &[retype("a", "varchar(10)", "text")],
        )
        .expect("admitted");
        for (broken, runs) in [("other", true), (quoted.as_str(), false)] {
            let mut db = Fresh::memory();
            let c = db.connection();
            c.execute_batch(&format!(
                "{stored}; CREATE TABLE other (b int CHECK (b > 0)); \
                 PRAGMA ignore_check_constraints = ON; INSERT INTO {broken} (b) VALUES (-1); \
                 PRAGMA ignore_check_constraints = OFF"
            ))
            .expect("filled");
            let ran = run(c, &statements);
            assert_eq!(ran.is_ok(), runs, "{table}, {broken}: {ran:?}");
        }
    }
}

/// Everything the statements could change: the schema's rows, every row of
/// every table SQLite keeps for itself, and the connection's states.
fn held(c: &Connection) -> Vec<String> {
    let mut out = read(
        c,
        "SELECT quote(rowid) || quote(type) || quote(name) || quote(tbl_name) || \
         quote(rootpage) || quote(sql) FROM sqlite_schema ORDER BY rowid",
    );
    let kept = read(
        c,
        "SELECT name FROM sqlite_schema WHERE name GLOB 'sqlite_*' AND type = 'table' \
         ORDER BY name",
    );
    assert_eq!(kept, ["sqlite_sequence", "sqlite_stat1", "sqlite_stat4"]);
    for table in kept {
        let row: Vec<String> = pragma::columns(c, &table)
            .expect("columns")
            .iter()
            .map(|column| format!("quote({})", column.text(table_xinfo::NAME).expect("name")))
            .collect();
        let row = row.join(" || ',' || ");
        out.extend(read(
            c,
            &format!("SELECT '{table}: ' || {row} FROM {table}"),
        ));
    }
    for state in [
        "schema_version",
        "user_version",
        "application_id",
        "foreign_keys",
        "writable_schema",
        "legacy_alter_table",
        "journal_mode",
        "auto_vacuum",
    ] {
        let said = read(c, &format!("PRAGMA {state}")).join(",");
        out.push(format!("{state}={said}"));
    }
    out
}

/// Beside the edited table's text and the schema's version, an edit leaves all
/// of it: here, too, the statistics a table renamed away left under the name
/// of the view the edit creates, which dropping a table of that name deletes.
#[test]
fn an_edit_changes_the_one_text_and_nothing_else_the_database_holds() {
    let mut db = Fresh::memory();
    filled(&mut db);
    let c = db.connection();
    c.execute_batch(
        "CREATE TABLE u (x varchar(5) PRIMARY KEY, y); INSERT INTO u VALUES ('k', 1); \
         CREATE TABLE s (id integer PRIMARY KEY AUTOINCREMENT, v); CREATE INDEX s_v ON s (v); \
         CREATE TRIGGER s_in AFTER INSERT ON s BEGIN INSERT INTO log VALUES (new.v); END; \
         INSERT INTO s (v) VALUES (1), (2), (2); \
         CREATE TABLE __pbps_schema_cookie (a, b); \
         CREATE INDEX left_a ON __pbps_schema_cookie (a); \
         INSERT INTO __pbps_schema_cookie VALUES (1, 2), (1, 3), (4, 5); \
         ANALYZE; ALTER TABLE __pbps_schema_cookie RENAME TO renamed; \
         INSERT INTO sqlite_sequence VALUES ('__pbps_schema_cookie', 9); \
         PRAGMA user_version = 7; PRAGMA application_id = 42",
    )
    .expect("furnished");
    let before = held(c);
    for under in ["sqlite_sequence", "sqlite_stat1", "sqlite_stat4"] {
        let row = format!("{under}: '__pbps_schema_cookie'");
        assert!(before.iter().any(|line| line.starts_with(&row)), "{under}");
    }
    let both = [
        (name(), STORED, vec![retype("a", "varchar(10)", "text")]),
        (
            TableName::new("main", "u"),
            "CREATE TABLE u (x varchar(5) PRIMARY KEY, y)",
            vec![retype("x", "varchar(5)", "text")],
        ),
    ];
    run(c, &together(&both)).expect("runs");
    let after = held(c);
    let version = |lines: &[String]| {
        let at = lines
            .iter()
            .position(|line| line.starts_with("schema_version="));
        at.map(|at| lines[at].clone()).expect("a version")
    };
    assert_ne!(version(&before), version(&after));
    let expected: Vec<String> = before
        .iter()
        .map(|line| {
            if line.starts_with("schema_version=") {
                version(&after)
            } else {
                line.replace("a varchar(10) NOT NULL", "a text NOT NULL")
                    .replace("x varchar(5) PRIMARY KEY", "x text PRIMARY KEY")
            }
        })
        .collect();
    assert_eq!(after, expected);
}

fn together(tables: &[(TableName, &str, Vec<StoredRetype>)]) -> Vec<Statement> {
    let edits: Vec<_> = tables
        .iter()
        .map(|(name, stored, columns)| Edit {
            name,
            stored,
            columns,
        })
        .collect();
    statements(&edits).expect("admitted")
}

/// `count` tables, each with one column to retype.
fn many(count: usize) -> (Vec<String>, Vec<Statement>) {
    let texts: Vec<String> = (0..count)
        .map(|at| format!("CREATE TABLE t{at} (a varchar(10), b int CHECK (b > 0))"))
        .collect();
    let tables: Vec<_> = texts
        .iter()
        .enumerate()
        .map(|(at, stored)| {
            (
                TableName::new("main", format!("t{at}")),
                stored.as_str(),
                vec![retype("a", "varchar(10)", "text")],
            )
        })
        .collect();
    let statements = together(&tables);
    (texts, statements)
}

/// However many tables, the switch is turned on and reset once and the schema
/// is read again once: each of those costs the whole schema.
#[test]
fn many_tables_are_edited_by_the_statements_one_is() {
    for count in [1, 2, 600] {
        let (texts, statements) = many(count);
        assert_eq!(statements.len(), 5, "{count}");
        let mut db = Fresh::memory();
        let c = db.connection();
        c.execute_batch(&texts.join(";")).expect("tables");
        run(c, &statements).expect("runs");
        assert_eq!(
            read(
                c,
                "SELECT count(*) FROM sqlite_schema WHERE sql LIKE '%a text%'"
            ),
            [count.to_string()]
        );
    }
}

/// One table of several that is not as planned refuses the whole edit, before
/// the write or after it, and nothing of it stands.
#[test]
fn one_table_that_fails_a_check_leaves_every_table_as_it_was() {
    for (setup, why) in [
        (
            "ALTER TABLE t2 ADD COLUMN c",
            "`main.t2`: the table's stored text is not the one",
        ),
        (
            "PRAGMA ignore_check_constraints = ON; INSERT INTO t2 (b) VALUES (-1); \
             PRAGMA ignore_check_constraints = OFF",
            "`main.t2`: `PRAGMA quick_check`",
        ),
    ] {
        let (texts, statements) = many(5);
        let mut db = Fresh::memory();
        let c = db.connection();
        c.execute_batch(&texts.join(";")).expect("tables");
        c.execute_batch(setup).expect(setup);
        let schema = "SELECT sql FROM sqlite_schema ORDER BY rowid";
        let before = (read(c, schema), read(c, "PRAGMA schema_version"));
        let refused = run(c, &statements).expect_err(setup);
        assert!(refused.contains(why), "{refused}");
        assert_eq!(
            (read(c, schema), read(c, "PRAGMA schema_version")),
            before,
            "{setup}"
        );
        assert_eq!(read(c, "PRAGMA writable_schema"), ["0"], "{setup}");
    }
}

/// A table is found among the stored texts by its name as SQLite compares it,
/// however the file and the plan each spell it.
#[test]
fn a_table_named_in_another_case_is_edited() {
    let mut db = Fresh::memory();
    let c = db.connection();
    let stored = "CREATE TABLE Parts (a varchar(10))";
    c.execute_batch(stored).expect("table");
    let statements = one(
        &TableName::new("main", "PARTS"),
        stored,
        &[retype("a", "varchar(10)", "text")],
    )
    .expect("admitted");
    run(c, &statements).expect("runs");
    assert_eq!(
        read(c, "SELECT sql FROM sqlite_schema WHERE name = 'Parts'"),
        ["CREATE TABLE Parts (a text)"]
    );
}
