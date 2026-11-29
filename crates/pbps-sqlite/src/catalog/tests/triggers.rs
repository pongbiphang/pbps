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
    // and the plan for it is refused as one this does not build.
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
    let refused = plan(
        (&pulled.schema, &ids(&pulled.schema, &[])),
        (&declared, &ids(&declared, &[])),
        &Sqlite::default(),
    )
    .expect_err("an edit is not built");
    assert!(
        refused.contains("changing the trigger") && refused.contains("order_touch"),
        "{refused}"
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
