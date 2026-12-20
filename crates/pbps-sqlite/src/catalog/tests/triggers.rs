//! Triggers, read and compared (#3093): what the engine keeps of a trigger's
//! statement, what the reader makes of it, and what it leaves out. The first
//! tests are the design's measurements, repeated on the bundled library
//! (DEC-3093.1).

use pbps_db::catalog::{LimitationTarget, Pulled};
use pbps_model::{Module, ModuleId, ModuleKind, ObjectName};

use super::super::{RawCatalog, RawTrigger, RawView, assemble};
use super::{read, read_sql, warned};
use crate::emit::tests::{ids, plan};
use crate::tests::{Fresh, accepts, refusal};
use crate::{dialect::Sqlite, validate};

fn trigger_id(on: &str, name: &str) -> ModuleId {
    ModuleId::Trigger {
        on: ObjectName::new("main", on),
        name: name.into(),
    }
}

/// The stored text of the trigger `name`.
fn stored(fresh: &mut Fresh, name: &str) -> String {
    fresh
        .connection()
        .query(
            "SELECT sql FROM sqlite_schema WHERE type = 'trigger' AND name = ?1",
            &[pbps_db::sqlite::Value::Text(name.to_owned())],
        )
        .expect("the schema table")[0]
        .text(0)
        .expect("text")
        .to_owned()
}

fn definition<'a>(pulled: &'a Pulled, on: &str, name: &str) -> &'a str {
    &module(pulled, on, name).definition
}

fn module<'a>(pulled: &'a Pulled, on: &str, name: &str) -> &'a Module {
    pulled
        .schema
        .modules
        .get(&trigger_id(on, name))
        .unwrap_or_else(|| panic!("no trigger `{name}` on `{on}`: {:#?}", pulled.warnings))
}

/// The head is `CREATE TRIGGER` and the name, whatever was written there:
/// `IF NOT EXISTS` and the schema are gone, the layout and the comments from the
/// name to the closing `END` are kept, and what follows the `END` is dropped.
#[test]
fn the_schema_table_keeps_a_trigger_from_its_name_to_its_closing_end() {
    let mut fresh = Fresh::memory();
    let c = fresh.connection();
    c.execute_batch("CREATE TABLE t(a, b)").expect("table");
    c.execute_batch(
        "create   trigger  if not exists  trg  -- head comment\n after update of a , b on t   for each row\n when new.a <> old.a /* cond */\nbegin\n  update t set b = 1 ;  -- inner\n  select 1;\nend   -- trailing",
    )
    .expect("a trigger");
    c.execute_batch("CREATE TRIGGER main.\"Mixed Name\" BEFORE INSERT ON t BEGIN SELECT 1; END;")
        .expect("a quoted trigger");
    assert_eq!(
        stored(&mut fresh, "trg"),
        "CREATE TRIGGER trg  -- head comment\n after update of a , b on t   for each row\n when new.a <> old.a /* cond */\nbegin\n  update t set b = 1 ;  -- inner\n  select 1;\nend"
    );
    assert_eq!(
        stored(&mut fresh, "Mixed Name"),
        "CREATE TRIGGER \"Mixed Name\" BEFORE INSERT ON t BEGIN SELECT 1; END"
    );
}

#[test]
fn a_trigger_may_share_a_tables_name_and_not_another_triggers_on_any_table() {
    let mut fresh = Fresh::memory();
    let c = fresh.connection();
    c.execute_batch("CREATE TABLE t(a); CREATE TABLE u(a)")
        .expect("tables");
    c.execute_batch("CREATE TRIGGER t AFTER INSERT ON t BEGIN SELECT 1; END")
        .expect("a trigger named like its table");
    c.execute_batch("CREATE TRIGGER u AFTER INSERT ON t BEGIN SELECT 1; END")
        .expect("a trigger named like another table");
    c.execute_batch("CREATE TRIGGER g AFTER INSERT ON t BEGIN SELECT 1; END")
        .expect("a trigger");
    // The same name on another table, and in another ASCII case, is taken.
    for second in [
        "CREATE TRIGGER g AFTER INSERT ON u BEGIN SELECT 1; END",
        "CREATE TRIGGER G AFTER INSERT ON u BEGIN SELECT 1; END",
    ] {
        let said = c.execute_batch(second).expect_err(second).to_string();
        assert!(said.contains("already exists"), "{said}");
    }
}

#[test]
fn instead_of_is_taken_on_a_view_and_refused_on_a_table() {
    let setup = "CREATE TABLE t(a); CREATE VIEW v AS SELECT a FROM t; ";
    let trigger = |when: &str, on: &str| {
        format!("{setup}CREATE TRIGGER g {when} INSERT ON {on} BEGIN SELECT 1; END")
    };
    assert!(accepts(&trigger("INSTEAD OF", "v")));
    let said = refusal(&trigger("INSTEAD OF", "t"));
    assert!(said.contains("cannot create INSTEAD OF"), "{said}");
    // And the other two are a table's, not a view's.
    assert!(accepts(&trigger("AFTER", "t")) && !accepts(&trigger("AFTER", "v")));
}

/// A temporary trigger lives in the temporary schema, on a temporary table or on
/// one of `main`: never in `main`'s, so the reader says it is not read.
#[test]
fn a_temporary_trigger_lives_in_the_temporary_schema_table_and_is_not_read() {
    let mut fresh = Fresh::memory();
    let c = fresh.connection();
    c.execute_batch(
        "CREATE TABLE t(a); CREATE TEMP TRIGGER tt AFTER INSERT ON main.t BEGIN SELECT 1; END",
    )
    .expect("setup");
    let count = |schema: &str| {
        c.query(
            &format!("SELECT count(*) FROM {schema} WHERE name = 'tt'"),
            &[],
        )
        .expect("count")[0]
            .integer(0)
            .expect("integer")
    };
    assert_eq!(
        (count("main.sqlite_schema"), count("temp.sqlite_schema")),
        (0, 1)
    );
    let pulled = read(&mut fresh);
    assert!(pulled.schema.modules.is_empty() && pulled.unmanaged_modules.is_empty());
    assert!(
        warned(&pulled, "the trigger `tt` is in the temporary database"),
        "{:#?}",
        pulled.warnings
    );
}

/// `ON` may name the table with its schema, and is then what the engine keeps:
/// the reader takes it as it stands, and the table is spelt as the table is.
#[test]
fn a_trigger_on_a_table_written_in_another_case_or_with_its_schema_is_read_on_that_table() {
    let (mut fresh, pulled) = read_sql(
        "CREATE TABLE Orders(a); \
         CREATE TRIGGER g AFTER INSERT ON ORDERS BEGIN SELECT 1; END; \
         CREATE TRIGGER h AFTER INSERT ON main.orders BEGIN SELECT 2; END",
    );
    assert!(pulled.warnings.is_empty(), "{:#?}", pulled.warnings);
    // The catalog keeps the spelling of the statement; the declaration has the
    // table's, which is what it names.
    let table = fresh
        .connection()
        .query("SELECT tbl_name FROM sqlite_schema WHERE name = 'g'", &[])
        .expect("tbl_name")[0]
        .text(0)
        .expect("text")
        .to_owned();
    assert_eq!(table, "ORDERS");
    assert_eq!(
        definition(&pulled, "Orders", "g"),
        "AFTER INSERT ON ORDERS BEGIN SELECT 1; END"
    );
    assert_eq!(
        definition(&pulled, "Orders", "h"),
        "AFTER INSERT ON main.orders BEGIN SELECT 2; END"
    );
}

/// The acceptance case of the design: a row trigger, an `UPDATE OF` trigger
/// with `WHEN` and an `INSTEAD OF` trigger on a view, with a body of several
/// statements that ends in `CASE ... END`.
const TRIGGERS: &str = "\
CREATE TABLE orders(id integer, status text, updated_at integer);
CREATE TABLE audit(id integer, note text);
CREATE VIEW open_orders AS SELECT id, status FROM orders WHERE status = 'open';
CREATE TRIGGER order_added AFTER INSERT ON orders
FOR EACH ROW
BEGIN
  INSERT INTO audit VALUES (new.id, 'added; really');
END;
CREATE TRIGGER order_touch AFTER UPDATE OF status ON orders
FOR EACH ROW WHEN new.status <> old.status
BEGIN
  UPDATE orders SET updated_at = unixepoch() WHERE id = new.id;
  SELECT CASE WHEN new.status = 'done' THEN 'END' END;
END;
CREATE TRIGGER IF NOT EXISTS open_add INSTEAD OF INSERT ON open_orders -- keeps the status
BEGIN INSERT INTO orders (id, status) VALUES (new.id, 'open'); END -- dropped
;
";

#[test]
fn a_row_trigger_an_update_of_trigger_and_an_instead_of_trigger_are_read_as_declarations() {
    let (_, pulled) = read_sql(TRIGGERS);
    assert!(pulled.warnings.is_empty(), "{:#?}", pulled.warnings);
    assert!(pulled.unmanaged_modules.is_empty() && pulled.limitations.is_empty());
    assert_eq!(
        definition(&pulled, "orders", "order_added"),
        "AFTER INSERT ON orders\nFOR EACH ROW\nBEGIN\n  INSERT INTO audit VALUES (new.id, 'added; really');\nEND"
    );
    assert!(
        definition(&pulled, "orders", "order_touch")
            .ends_with("SELECT CASE WHEN new.status = 'done' THEN 'END' END;\nEND")
    );
    assert_eq!(
        definition(&pulled, "open_orders", "open_add"),
        "INSTEAD OF INSERT ON open_orders -- keeps the status\nBEGIN INSERT INTO orders (id, status) VALUES (new.id, 'open'); END"
    );
    // What was read is declarable: nothing the reader wrote is refused.
    for (id, module) in &pulled.schema.modules {
        let found = validate::module(id, module);
        assert!(found.is_empty(), "{id:?}: {found:?}");
        assert!(matches!(
            module.kind,
            ModuleKind::View | ModuleKind::Trigger
        ));
    }
    assert!(
        pbps_dialect::check_module_names(&pulled.schema, &Sqlite::default()).is_empty()
            && pbps_model::module::check_names(&pulled.schema).is_empty()
    );
}

/// What is read is the statement the engine makes the trigger from again: the
/// declaration, written after the name, reads back as itself, and so a plan of
/// what was read against what is declared is empty.
#[test]
fn a_trigger_made_again_from_its_declaration_reads_back_as_itself_and_the_plan_is_empty() {
    let (_, pulled) = read_sql(TRIGGERS);
    let mut again = Fresh::memory();
    again
        .connection()
        .execute_batch(
            "CREATE TABLE orders(id integer, status text, updated_at integer); \
             CREATE TABLE audit(id integer, note text); \
             CREATE VIEW open_orders AS SELECT id, status FROM orders WHERE status = 'open';",
        )
        .expect("tables");
    for (id, module) in &pulled.schema.modules {
        let ModuleId::Trigger { name, .. } = id else {
            continue;
        };
        let sql = format!("CREATE TRIGGER \"{name}\" {};", module.definition);
        again.connection().execute(&sql, &[]).expect(&sql);
    }
    assert_eq!(read(&mut again).schema, pulled.schema);
    // Negative: layout aside, a statement of the body that differs is a change,
    // and the plan for it makes the trigger again.
    let same = plan(
        (&pulled.schema, &ids(&pulled.schema, &[])),
        (&pulled.schema, &ids(&pulled.schema, &[])),
        &Sqlite::default(),
    )
    .expect("an empty plan");
    assert!(same.is_empty(), "{same:#?}");
    let mut declared = pulled.schema.clone();
    let touch = declared
        .modules
        .get_mut(&trigger_id("orders", "order_touch"))
        .expect("declared");
    touch.definition = touch.definition.replace("'done'", "'closed'");
    let edited = plan(
        (&pulled.schema, &ids(&pulled.schema, &[])),
        (&declared, &ids(&declared, &[])),
        &Sqlite::default(),
    )
    .expect("an edit plans");
    let sql: Vec<&str> = edited.iter().map(|s| s.sql.as_str()).collect();
    assert_eq!(sql.len(), 2, "{sql:#?}");
    assert_eq!(sql[0], "DROP TRIGGER main.\"order_touch\";");
    assert!(
        sql[1].starts_with("CREATE TRIGGER main.\"order_touch\" AFTER UPDATE"),
        "{sql:#?}"
    );
}

/// A trigger belongs to what it is on: where that is not read, the trigger is
/// not either, and is named with the reason.
#[test]
fn a_trigger_on_what_is_not_read_is_left_out_with_the_reason() {
    let (_, pulled) = read_sql(
        "CREATE TABLE t(a int); CREATE TABLE odd(a untyped); \
         CREATE VIEW listed(x) AS SELECT a FROM t; \
         CREATE TRIGGER on_odd AFTER INSERT ON odd BEGIN SELECT 1; END; \
         CREATE TRIGGER on_listed INSTEAD OF INSERT ON listed BEGIN SELECT 1; END; \
         CREATE TRIGGER kept AFTER INSERT ON t BEGIN SELECT 1; END",
    );
    assert!(module(&pulled, "t", "kept").kind == ModuleKind::Trigger);
    for (on, name) in [("odd", "on_odd"), ("listed", "on_listed")] {
        let id = trigger_id(on, name);
        assert!(!pulled.schema.modules.contains_key(&id), "{name}");
        let left = pulled
            .unmanaged_modules
            .iter()
            .find(|m| m.target == LimitationTarget::module(id.clone()))
            .unwrap_or_else(|| panic!("{name}: {:#?}", pulled.unmanaged_modules));
        assert_eq!(
            left.why,
            format!("trigger `{name}` on `{on}` is not read: `{on}` is not read")
        );
        assert!(warned(&pulled, &left.why));
    }
}

/// A name no declaration may have is not one a trigger is read under.
#[test]
fn a_trigger_with_a_name_this_tool_keeps_is_left_out() {
    let (_, pulled) = read_sql(
        "CREATE TABLE t(a); CREATE TRIGGER __pbps_lock AFTER INSERT ON t BEGIN SELECT 1; END",
    );
    assert!(pulled.schema.modules.is_empty());
    assert_eq!(pulled.unmanaged_modules.len(), 1);
    assert!(
        pulled.unmanaged_modules[0].why.contains("this tool keeps"),
        "{}",
        pulled.unmanaged_modules[0].why
    );
}

/// What a file whose schema table was written by hand can hold, asked of the
/// pure function: a text that creates another name, one on another table than
/// the catalog's, and one that is not understood.
#[test]
fn a_trigger_whose_text_disagrees_with_the_catalog_is_left_out_with_the_reason() {
    let view = RawView {
        name: "v".into(),
        sql: "CREATE VIEW v AS SELECT 1".into(),
    };
    let raw = |name: &str, table: &str, sql: &str| RawCatalog {
        views: vec![RawView {
            name: view.name.clone(),
            sql: view.sql.clone(),
        }],
        triggers: vec![RawTrigger {
            name: name.into(),
            table: table.into(),
            sql: sql.into(),
        }],
        ..RawCatalog::default()
    };
    for (name, table, sql, why) in [
        (
            "g",
            "v",
            "CREATE TRIGGER other INSTEAD OF INSERT ON v BEGIN SELECT 1; END",
            "its text creates `other`",
        ),
        (
            "g",
            "v",
            "CREATE TRIGGER g INSTEAD OF INSERT ON w BEGIN SELECT 1; END",
            "its text puts it on `w`, and the catalog on `v`",
        ),
        (
            "g",
            "v",
            "CREATE TRIGGER g INSTEAD OF INSERT ON temp.v BEGIN SELECT 1; END",
            "its text puts it on `temp.v`",
        ),
        (
            "g",
            "v",
            "CREATE TRIGGER g INSTEAD OF INSERT BEGIN SELECT 1; END",
            "no `ON` clause",
        ),
        (
            "g",
            "v",
            "CREATE TEMP TRIGGER g INSTEAD OF INSERT ON v BEGIN SELECT 1; END",
            "a temporary trigger",
        ),
        (
            "g",
            "v",
            "CREATE TEMPORARY TRIGGER g INSTEAD OF INSERT ON v BEGIN SELECT 1; END",
            "a temporary trigger",
        ),
        (
            "g",
            "v",
            "CREATE TRIGGER IF NOT EXISTS g INSTEAD OF INSERT ON v BEGIN SELECT 1; END",
            "its text creates `IF`",
        ),
        (
            "g",
            "v",
            "CREATE TRIGGER main.g INSTEAD OF INSERT ON v BEGIN SELECT 1; END",
            "a schema-qualified name",
        ),
        (
            "g",
            "v",
            "CREATE TRIGGER g INSTEAD OF INSERT ON v BEGIN SELECT 'open; END",
            "never closes",
        ),
    ] {
        let pulled = assemble(&raw(name, table, sql));
        assert!(!pulled.schema.modules.contains_key(&trigger_id(table, name)));
        assert_eq!(pulled.unmanaged_modules.len(), 1, "{sql}");
        let found = &pulled.unmanaged_modules[0].why;
        assert!(found.contains(why), "{sql}: {found}");
        assert!(warned(&pulled, found), "{sql}");
    }
    // Negative: the same catalog with a text that agrees reads it.
    let pulled = assemble(&raw(
        "g",
        "v",
        "CREATE TRIGGER g INSTEAD OF INSERT ON V BEGIN SELECT 1; END",
    ));
    assert!(
        pulled.unmanaged_modules.is_empty(),
        "{:#?}",
        pulled.warnings
    );
    assert_eq!(
        definition(&pulled, "v", "g"),
        "INSTEAD OF INSERT ON V BEGIN SELECT 1; END"
    );
}

// What changing a trigger and what is around it does (#3093, PR 2): the
// measurements the plan's order, its restatements and its refusals rest on.

/// Tables, two columns `b`, and a view over `t`.
const AROUND: &str = "CREATE TABLE t(a int, b int, c int NOT NULL, CONSTRAINT k CHECK (a > 0)); \
     CREATE TABLE u(x, b); CREATE TABLE log(y); CREATE INDEX i ON u(x); \
     CREATE VIEW v AS SELECT * FROM t;";

/// `AROUND` with `sql` run on it.
fn around(sql: &str) -> Fresh {
    let mut fresh = Fresh::memory();
    fresh
        .connection()
        .execute_batch(&[AROUND, sql].concat())
        .unwrap_or_else(|e| panic!("{sql}: {e}"));
    fresh
}

/// The statements SQLite checks the whole schema before.
const CHECKED: [&str; 3] = [
    "ALTER TABLE u RENAME TO u2",
    "ALTER TABLE u RENAME COLUMN x TO x2",
    "ALTER TABLE u DROP COLUMN b",
];

/// Every other statement a plan writes around its modules.
const UNCHECKED: [&str; 10] = [
    "ALTER TABLE t ADD COLUMN z",
    "ALTER TABLE t ALTER COLUMN b SET NOT NULL",
    "ALTER TABLE t ALTER COLUMN c DROP NOT NULL",
    "ALTER TABLE t ADD CONSTRAINT k2 CHECK (b > 0)",
    "ALTER TABLE t DROP CONSTRAINT k",
    "CREATE INDEX i2 ON t(a)",
    "DROP INDEX i",
    "CREATE TABLE more(m)",
    "CREATE VIEW more AS SELECT 1 AS one",
    "DROP TABLE log",
];

#[test]
fn a_trigger_naming_what_is_not_there_fails_the_checked_statements_on_every_table() {
    for broken in [
        "CREATE TRIGGER g AFTER INSERT ON t BEGIN SELECT 1 FROM gone; END",
        "CREATE TRIGGER g AFTER INSERT ON t BEGIN INSERT INTO gone VALUES (1); END",
        "CREATE TRIGGER g AFTER INSERT ON t BEGIN SELECT new.nope; END",
        "CREATE TRIGGER g AFTER INSERT ON t WHEN new.nope BEGIN SELECT 1; END",
        "CREATE TRIGGER g AFTER INSERT ON t BEGIN SELECT nope FROM t; END",
        // A view that is away: what reads it is broken until it is back.
        "CREATE TRIGGER g AFTER INSERT ON t BEGIN SELECT a FROM v; END; DROP VIEW v",
    ] {
        for statement in CHECKED {
            let said = around(broken)
                .connection()
                .execute_batch(statement)
                .expect_err(broken)
                .to_string();
            assert!(said.contains("error in trigger g"), "{statement}: {said}");
        }
        for statement in UNCHECKED {
            // The one that makes the view again is the repair itself.
            around(broken)
                .connection()
                .execute_batch(statement)
                .unwrap_or_else(|e| panic!("{broken}; {statement}: {e}"));
        }
    }
    // Negative: a missing `UPDATE SET` target and a missing `UPDATE OF` column
    // are not checked.
    for silent in [
        "CREATE TRIGGER g AFTER INSERT ON t BEGIN UPDATE t SET nope = 1; END",
        "CREATE TRIGGER g AFTER UPDATE OF nope ON t BEGIN SELECT 1; END",
    ] {
        for statement in CHECKED {
            around(silent)
                .connection()
                .execute_batch(statement)
                .unwrap_or_else(|e| panic!("{silent}; {statement}: {e}"));
        }
    }
    // A view dropped and made again later in one transaction is away meanwhile.
    let mut fresh = around("CREATE TRIGGER g AFTER INSERT ON log BEGIN SELECT a FROM v; END");
    let said = fresh
        .connection()
        .execute_batch(
            "BEGIN; DROP VIEW v; ALTER TABLE u RENAME TO u2; \
             CREATE VIEW v AS SELECT * FROM t; COMMIT",
        )
        .expect_err("the view is away")
        .to_string();
    assert!(said.contains("no such table"), "{said}");
}

#[test]
fn a_trigger_is_created_with_names_that_do_not_resolve_except_its_target() {
    for sql in [
        "CREATE TRIGGER g AFTER UPDATE OF nope ON t BEGIN SELECT 1; END",
        "CREATE TRIGGER g AFTER INSERT ON t WHEN new.nope BEGIN SELECT 1; END",
        "CREATE TRIGGER g AFTER INSERT ON t WHEN (SELECT 1 FROM nope) BEGIN SELECT 1; END",
        "CREATE TRIGGER g AFTER INSERT ON t BEGIN INSERT INTO nope VALUES (1); END",
        "CREATE TRIGGER g INSTEAD OF UPDATE OF nope ON v BEGIN SELECT 1; END",
    ] {
        around(sql);
    }
    let said = refusal("CREATE TRIGGER g AFTER INSERT ON nope BEGIN SELECT 1; END");
    assert!(said.contains("no such table"), "{said}");
}

/// What one statement does to one trigger.
#[derive(Debug, PartialEq, Eq)]
enum Does {
    Refused,
    Rewrites,
    Leaves,
}

fn does(trigger: &str, statement: &str) -> Does {
    let mut fresh = around(&format!("CREATE TRIGGER g {trigger}"));
    let before = stored(&mut fresh, "g");
    match fresh.connection().execute_batch(statement) {
        Err(_) => Does::Refused,
        Ok(()) if stored(&mut fresh, "g") != before => Does::Rewrites,
        Ok(()) => Does::Leaves,
    }
}

#[test]
fn a_rename_rewrites_a_trigger_and_a_column_change_through_a_view_is_refused() {
    use Does::{Leaves, Refused, Rewrites};
    let rename_column = "ALTER TABLE t RENAME COLUMN b TO d";
    let drop_column = "ALTER TABLE t DROP COLUMN b";
    let rename_table = "ALTER TABLE t RENAME TO t2";
    for (trigger, on_rename, on_drop, on_table) in [
        // Reached directly: rewritten by a rename, refused for a drop.
        (
            "AFTER INSERT ON log BEGIN SELECT b FROM t; END",
            Rewrites,
            Refused,
            Rewrites,
        ),
        (
            "AFTER INSERT ON t BEGIN SELECT new.b; END",
            Rewrites,
            Refused,
            Rewrites,
        ),
        (
            "AFTER INSERT ON t WHEN new.b BEGIN SELECT 1; END",
            Rewrites,
            Refused,
            Rewrites,
        ),
        // An `UPDATE OF` list and an `UPDATE SET` target let the column go.
        (
            "AFTER UPDATE OF b ON t BEGIN SELECT 1; END",
            Rewrites,
            Leaves,
            Rewrites,
        ),
        (
            "AFTER INSERT ON log BEGIN UPDATE t SET b = 1; END",
            Rewrites,
            Leaves,
            Rewrites,
        ),
        // Reached through a view: refused, and a table rename leaves it.
        (
            "AFTER INSERT ON log BEGIN SELECT b FROM v; END",
            Refused,
            Refused,
            Leaves,
        ),
        (
            "INSTEAD OF INSERT ON v BEGIN SELECT new.b; END",
            Refused,
            Refused,
            Leaves,
        ),
        // A star and a column list take what the drop leaves.
        (
            "AFTER INSERT ON log BEGIN INSERT INTO log SELECT * FROM t; END",
            Leaves,
            Leaves,
            Rewrites,
        ),
        (
            "AFTER INSERT ON log BEGIN INSERT INTO t (a, b, c) VALUES (1, 2, 3); END",
            Rewrites,
            Leaves,
            Rewrites,
        ),
    ] {
        assert_eq!(does(trigger, rename_column), on_rename, "{trigger}");
        assert_eq!(does(trigger, drop_column), on_drop, "{trigger}");
        assert_eq!(does(trigger, rename_table), on_table, "{trigger}");
    }
}

#[test]
fn a_column_rename_and_a_column_drop_rewrite_a_double_quoted_string_and_nothing_else_does() {
    let trigger = "AFTER INSERT ON t BEGIN SELECT \"hello\"; END";
    for statement in [
        "ALTER TABLE u RENAME COLUMN x TO x2",
        "ALTER TABLE u DROP COLUMN b",
    ] {
        assert_eq!(does(trigger, statement), Does::Rewrites, "{statement}");
    }
    for statement in UNCHECKED.into_iter().chain(["ALTER TABLE u RENAME TO u2"]) {
        assert_eq!(does(trigger, statement), Does::Leaves, "{statement}");
    }
    // A view's string is rewritten by the same two statements.
    for (statement, rewritten) in [
        ("ALTER TABLE u DROP COLUMN b", true),
        ("ALTER TABLE u RENAME COLUMN x TO x2", true),
        ("ALTER TABLE u RENAME TO u2", false),
    ] {
        let mut fresh = around("CREATE VIEW says AS SELECT \"hi\" AS k FROM log");
        let c = fresh.connection();
        c.execute_batch(statement).expect(statement);
        let stored = c
            .query("SELECT sql FROM sqlite_schema WHERE name = 'says'", &[])
            .expect("the view")[0]
            .text(0)
            .expect("text")
            .to_owned();
        assert_eq!(stored.contains("'hi'"), rewritten, "{statement}: {stored}");
    }
    // The restatement: dropped before, made again after, it is stored as
    // declared.
    let mut fresh = around(&format!("CREATE TRIGGER g {trigger}"));
    fresh
        .connection()
        .execute_batch(&format!(
            "BEGIN; DROP TRIGGER main.\"g\"; ALTER TABLE u DROP COLUMN b; \
             CREATE TRIGGER main.\"g\" {trigger}; COMMIT"
        ))
        .expect("the restatement");
    assert_eq!(
        stored(&mut fresh, "g"),
        format!("CREATE TRIGGER \"g\" {trigger}")
    );
}

#[test]
fn dropping_a_table_or_view_drops_its_triggers() {
    for (trigger, dropped) in [
        (
            "CREATE TRIGGER g INSTEAD OF INSERT ON v BEGIN SELECT 1; END",
            "DROP VIEW v",
        ),
        (
            "CREATE TRIGGER g AFTER INSERT ON t BEGIN SELECT 1; END",
            "DROP VIEW v; DROP TABLE t",
        ),
    ] {
        let mut fresh = around(trigger);
        let c = fresh.connection();
        c.execute_batch(dropped).expect(dropped);
        let said = c
            .execute_batch("DROP TRIGGER g")
            .expect_err("it went with its target")
            .to_string();
        assert!(said.contains("no such trigger"), "{said}");
    }
    // Negative: a view's drop leaves a table's trigger, named in either case.
    let mut fresh = around("CREATE TRIGGER g AFTER INSERT ON t BEGIN SELECT 1; END");
    fresh
        .connection()
        .execute_batch("DROP VIEW v; DROP TRIGGER main.\"G\"")
        .expect("the trigger stands");
}

#[test]
fn update_of_fires_only_for_a_spelling_it_lists_and_ignores_a_column_that_is_gone() {
    // (the list, the table's shape, the update, whether the trigger fired)
    for (listed, shape, write, fires) in [
        ("rowid", "a, b", "rowid = rowid", true),
        ("_rowid_", "a, b", "_rowid_ = _rowid_", true),
        ("oid", "a, b", "oid = oid", true),
        // Another name of the same rowid is another column to the list.
        ("rowid", "a, b", "oid = oid", false),
        ("rowid", "a INTEGER PRIMARY KEY, b", "a = a", false),
        ("\"B\"", "a, b", "b = b", true),
        ("'b'", "a, b", "b = b", true),
        ("[b], `a`", "a, b", "b = b", true),
        ("a", "a, b", "b = b", false),
    ] {
        let mut fresh = Fresh::memory();
        let c = fresh.connection();
        c.execute_batch(&format!(
            "CREATE TABLE r({shape}); CREATE TABLE seen(w); \
             CREATE TRIGGER g AFTER UPDATE OF {listed} ON r BEGIN INSERT INTO seen VALUES (1); END; \
             INSERT INTO r (a, b) VALUES (1, 2); UPDATE r SET {write}"
        ))
        .unwrap_or_else(|e| panic!("{listed}: {e}"));
        let fired = c.query("SELECT count(*) FROM seen", &[]).expect("count")[0]
            .integer(0)
            .expect("integer");
        assert_eq!(fired == 1, fires, "{listed} on {write}");
    }
    // The dropped column stays in the list and no update is of it any more; the
    // columns beside it still fire the trigger.
    let mut fresh = Fresh::memory();
    let c = fresh.connection();
    c.execute_batch(
        "CREATE TABLE r(a, b); CREATE TABLE seen(w); \
         CREATE TRIGGER g AFTER UPDATE OF a, b ON r BEGIN INSERT INTO seen VALUES (1); END; \
         ALTER TABLE r DROP COLUMN b; INSERT INTO r VALUES (1); UPDATE r SET a = a",
    )
    .expect("the drop is accepted");
    assert!(stored(&mut fresh, "g").contains("UPDATE OF a, b"));
}
