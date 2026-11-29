//! A resolver-settled plan that adds, replaces or drops an exclusion
//! constraint of an ordinary table applies like an unresolved one (#3127,
//! DEC-3127.1): beside whatever else it changes on that table, and with the
//! trigger a deferrable one is rechecked by.
use super::resolved_attach3075::{Project, engines};
use super::resolved_parent_add3079::refused_beside;
use super::succeeds;

/// A standing expression index, which makes a change on the table one only
/// the resolver can settle.
const FLAT: &str = "CREATE SCHEMA app; \
    CREATE TABLE app.t (id integer NOT NULL, k integer NOT NULL); \
    CREATE INDEX t_e ON app.t ((id + 5))";

const UNIQUE: &str = "ALTER TABLE app.t ADD CONSTRAINT t_uq UNIQUE (k)";

const COLUMN: &str = "ALTER TABLE app.t ADD COLUMN z integer";

const EXPRESSION: &str = "k WITH =, (id + 1) WITH =";

const DROP: &str = "ALTER TABLE app.t DROP CONSTRAINT t_a";

/// An exclusion constraint over these keys, with `timing` after them.
fn excludes(name: &str, keys: &str, timing: &str) -> String {
    format!("ALTER TABLE app.t ADD CONSTRAINT {name} EXCLUDE USING btree ({keys}){timing}")
}

/// Plans and applies each change on its own copy of the table, on both engines.
fn applies_each(cases: &[(&str, String)]) {
    engines(|server, image| {
        for (slug, change) in cases {
            let p = Project::new(server, image, slug, &[FLAT], change);
            p.applies(&p.plan());
        }
    });
}

#[test]
#[ignore = "needs PostgreSQL 18 and 16 and a Docker daemon; set PBPS_TEST_PG_DB, PBPS_TEST_PG_OLD_DB and their scratch images"]
fn a_resolved_exclusion_applies_beside_a_unique_constraint_and_a_column() {
    let cases = [("res3127-now", ""), ("res3127-defer", " DEFERRABLE")].map(|(slug, timing)| {
        let excluded = excludes("t_a", EXPRESSION, timing);
        (slug, format!("{excluded}; {UNIQUE}; {COLUMN}"))
    });
    applies_each(&cases);
}

/// A column added beside the exclusion is enough, and so is an exclusion over
/// columns alone.
#[test]
#[ignore = "needs PostgreSQL 18 and 16 and a Docker daemon; set PBPS_TEST_PG_DB, PBPS_TEST_PG_OLD_DB and their scratch images"]
fn a_resolved_exclusion_applies_beside_an_added_column() {
    let expression = excludes("t_a", EXPRESSION, "");
    let columns = excludes("t_a", "k WITH =", "");
    applies_each(&[
        ("res3127-col", format!("{expression}; {COLUMN}")),
        ("res3127-keys", format!("{columns}; {COLUMN}")),
    ]);
}

/// Nor does it take a change of the table's own surface: another exclusion or
/// an index of the table that sorts before the exclusion is enough. The column
/// that has the resolver asked is added to another table.
#[test]
#[ignore = "needs PostgreSQL 18 and 16 and a Docker daemon; set PBPS_TEST_PG_DB, PBPS_TEST_PG_OLD_DB and their scratch images"]
fn a_resolved_exclusion_applies_beside_another_index_of_its_table() {
    const OTHER: &str = "CREATE TABLE app.u (id integer NOT NULL); \
        CREATE INDEX u_e ON app.u ((id + 7))";
    let added = excludes("t_b", EXPRESSION, "");
    let cases = [
        ("res3127-two", excludes("t_a", "id WITH =", "")),
        ("res3127-index", "CREATE INDEX t_a ON app.t (id)".to_owned()),
    ];
    engines(|server, image| {
        for (slug, first) in &cases {
            let change = format!("{first}; {added}; ALTER TABLE app.u ADD COLUMN z integer");
            let p = Project::new(server, image, slug, &[FLAT, OTHER], &change);
            p.applies(&p.plan());
        }
    });
}

/// The trigger a deferrable exclusion is rechecked by arrives with it, goes
/// with it, and is replaced with it.
#[test]
#[ignore = "needs PostgreSQL 18 and 16 and a Docker daemon; set PBPS_TEST_PG_DB, PBPS_TEST_PG_OLD_DB and their scratch images"]
fn a_resolved_deferrable_exclusion_applies_added_replaced_and_dropped() {
    let standing = excludes("t_a", EXPRESSION, " DEFERRABLE");
    let replaced = excludes("t_a", "k WITH =", " DEFERRABLE INITIALLY DEFERRED");
    engines(|server, image| {
        let added = Project::new(
            server,
            image,
            "res3127-add",
            &[FLAT],
            &format!("{standing}; {COLUMN}"),
        );
        added.applies(&added.plan());

        let before = [FLAT, &standing];
        let change = format!("{DROP}; {replaced}; {COLUMN}");
        let swapped = Project::new(server, image, "res3127-swap", &before, &change);
        swapped.applies(&swapped.plan());

        let change = format!("{DROP}; {COLUMN}");
        let dropped = Project::new(server, image, "res3127-drop", &before, &change);
        succeeds(
            dropped
                .d
                .run(&["drop-exclusion", "app.t", "t_a", "--reason", "test"]),
        );
        dropped.applies(&dropped.plan());
    });
}

/// Crediting the exclusion its trigger credits nothing else: a trigger made on
/// the table during apply, beside the exclusion's own, is still refused by the
/// closing check.
#[test]
#[ignore = "needs PostgreSQL 18 and 16 and a Docker daemon; set PBPS_TEST_PG_DB, PBPS_TEST_PG_OLD_DB and their scratch images"]
fn a_resolved_deferrable_exclusion_still_refuses_a_trigger_it_does_not_make() {
    const NOOP: &str = "CREATE FUNCTION public.noop3127() RETURNS trigger LANGUAGE plpgsql \
        AS $$ BEGIN RETURN NULL; END $$";
    let change = format!("{}; {COLUMN}", excludes("t_a", EXPRESSION, " DEFERRABLE"));
    engines(|server, image| {
        let p = Project::new(server, image, "res3127-stray", &[FLAT], &change);
        super::on_server(p.connection(), NOOP);
        let plan = p.plan();
        refused_beside(
            &p,
            &plan,
            "ALTER TABLE",
            (
                "to_regclass('app.t_a') IS NOT NULL AND NOT EXISTS \
                 (SELECT 1 FROM pg_trigger WHERE tgname = 'stray3127')",
                "CREATE CONSTRAINT TRIGGER stray3127 AFTER INSERT ON app.t DEFERRABLE \
                 FOR EACH ROW EXECUTE FUNCTION public.noop3127()",
            ),
            "pg_trigger stray3127(app.t) arrived, and no change of the plan owns it",
            "app.t_a",
        );
        p.applies(&plan);
    });
}
