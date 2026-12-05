//! The read of the modules alone (DEC-3165.1): equal to the full read's modules,
//! over a catalog it asks less of.

use pbps_db::catalog::Pulled;

use super::read_sql;
use crate::catalog::{Scope, modules, read_scoped};

/// Views (one over a view, one the model cannot hold), a trigger on a table with
/// a foreign key to a table that carries none, a trigger spelling its table in
/// another case, a trigger on a view, a trigger on a table that is not read, and
/// a table that is only a table.
const FILE: &str = "\
CREATE TABLE customers (id integer PRIMARY KEY, name text UNIQUE);
CREATE TABLE orders (id integer PRIMARY KEY, customer integer REFERENCES customers (id), note text);
CREATE INDEX orders_by_customer ON orders (customer);
CREATE TABLE audit (note text);
CREATE TABLE odd (a untyped);
CREATE VIEW open_orders AS SELECT id, note FROM orders;
CREATE VIEW noted AS SELECT note FROM open_orders;
CREATE VIEW listed (x) AS SELECT id FROM orders;
CREATE TRIGGER added AFTER INSERT ON ORDERS BEGIN SELECT 1; END;
CREATE TRIGGER on_view INSTEAD OF INSERT ON open_orders BEGIN SELECT 1; END;
CREATE TRIGGER on_odd AFTER INSERT ON odd BEGIN SELECT 1; END;
";

fn ids(read: &Pulled) -> Vec<String> {
    read.schema
        .modules
        .keys()
        .map(|id| id.shown().to_string())
        .collect()
}

#[test]
fn the_modules_read_alone_are_the_full_reads_modules() {
    let (mut fresh, whole) = read_sql(FILE);
    let alone = modules(fresh.connection()).expect("the modules read");
    assert_eq!(alone, whole.schema.modules);
    assert_eq!(
        ids(&whole),
        [
            "main.noted",
            "main.open_orders",
            "main.open_orders.on_view",
            "main.orders.added",
        ]
    );
    // Negative: both leave out the view with a column list and the trigger on
    // the table that is not read.
    let left: Vec<&str> = whole
        .unmanaged_modules
        .iter()
        .map(|m| m.why.as_str())
        .collect();
    assert!(left.iter().any(|why| why.contains("`listed`")), "{left:?}");
    assert!(left.iter().any(|why| why.contains("`on_odd`")), "{left:?}");
}

#[test]
fn a_table_that_is_not_read_and_carries_no_trigger_changes_neither_reads_modules() {
    let (mut without, whole_without) = read_sql(FILE);
    let (mut with, whole_with) = read_sql(&format!("{FILE} CREATE TABLE stray (a untyped);"));
    assert_eq!(whole_with.schema.modules, whole_without.schema.modules);
    assert_eq!(
        modules(with.connection()).expect("the modules read"),
        modules(without.connection()).expect("the modules read")
    );
    // Negative: the full read does see the table, and says it is not read.
    assert!(
        whole_with.warnings.iter().any(|w| w.contains("`stray`")),
        "{:?}",
        whole_with.warnings
    );
}

#[test]
fn the_modules_read_asks_about_no_table_without_a_trigger() {
    let (mut fresh, _) = read_sql(FILE);
    let tables = |scope, fresh: &mut crate::tests::Fresh| -> Vec<String> {
        read_scoped(fresh.connection(), scope)
            .expect("the catalog reads")
            .tables
            .into_iter()
            .map(|t| t.name)
            .collect()
    };
    assert_eq!(tables(Scope::Modules, &mut fresh), ["odd", "orders"]);
    // Negative: the whole read asks about every table.
    assert_eq!(
        tables(Scope::Whole, &mut fresh),
        ["audit", "customers", "odd", "orders"]
    );
}

#[test]
fn a_trigger_is_matched_to_its_table_whichever_side_is_in_capitals() {
    let (mut fresh, whole) = read_sql(
        "CREATE TABLE Capital (a integer); CREATE TABLE small (a integer); \
         CREATE TABLE Quiet (a integer); \
         CREATE TRIGGER low AFTER INSERT ON capital BEGIN SELECT 1; END; \
         CREATE TRIGGER high AFTER INSERT ON SMALL BEGIN SELECT 1; END",
    );
    assert_eq!(whole.schema.modules.len(), 2, "{:?}", ids(&whole));
    assert_eq!(
        modules(fresh.connection()).expect("the modules read"),
        whole.schema.modules
    );
    // Negative: folding does not make the table without a trigger one of them.
    let asked: Vec<String> = read_scoped(fresh.connection(), Scope::Modules)
        .expect("the catalog reads")
        .tables
        .into_iter()
        .map(|t| t.name)
        .collect();
    assert_eq!(asked, ["Capital", "small"]);
}
