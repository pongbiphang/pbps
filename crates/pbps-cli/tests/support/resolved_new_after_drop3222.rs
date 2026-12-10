//! A surface a resolver-settled plan creates for the first time, beside the
//! drop of a routine its closing binding does not name, is created after that
//! drop, as a rebuilt one is (#3222, DEC-3222.1).
use super::resolved_attach3075::{Project, engines};
use super::text_of;

/// The routine the declared calls bind once its overload is gone, the overload,
/// a table with an expression index over the overload, and a standing
/// expression index elsewhere, which makes a plan that also adds a column one
/// only the resolver can settle.
const BASE: &str = "CREATE SCHEMA app; \
    CREATE FUNCTION app.f(numeric) RETURNS integer LANGUAGE sql IMMUTABLE \
      RETURN $1::integer; \
    CREATE FUNCTION app.f(integer) RETURNS integer LANGUAGE sql IMMUTABLE \
      RETURN $1 + 100; \
    CREATE TABLE app.t (id integer NOT NULL, k integer NOT NULL); \
    CREATE INDEX t_e ON app.t ((app.f(id))); \
    CREATE TABLE app.u (id integer NOT NULL); \
    CREATE INDEX u_e ON app.u ((id + 7))";

/// The overload leaves, the standing index is rebuilt onto the routine that
/// stays, and a new index calls it too.
const LEAVE: &str = "DROP INDEX app.t_e; \
    DROP FUNCTION app.f(integer); \
    CREATE INDEX t_e ON app.t ((app.f(id))); \
    CREATE INDEX t_n ON app.t (k, (app.f(id))); \
    ALTER TABLE app.u ADD COLUMN z integer";

/// A project over [`BASE`] that declares what [`LEAVE`] makes. A pull spells
/// each call with the cast the engine bound, which would pin it to one
/// overload; a person declares the call.
fn declaring(server: &str, image: &str, slug: &str) -> Project {
    let p = Project::new(server, image, slug, &[BASE], LEAVE);
    let path = p.d.dir.join("schema/app.t.yml");
    let pulled = std::fs::read_to_string(&path).unwrap();
    let declared = pulled
        .replace("app.f(id::numeric)", "app.f(id)")
        .replace("app.f((id)::numeric)", "app.f(id)");
    assert_ne!(declared, pulled, "{pulled}");
    std::fs::write(path, declared).unwrap();
    p
}

/// The routine the engine recorded that the index of this name calls.
fn binds(p: &Project, index: &str) -> String {
    text_of(
        p.connection(),
        &format!(
            "SELECT coalesce(string_agg(refobjid::regprocedure::text, ', '), '') \
             FROM pg_depend WHERE classid = 'pg_class'::regclass \
             AND objid = 'app.{index}'::regclass AND refclassid = 'pg_proc'::regclass"
        ),
    )
}

/// The position in the plan of the first step whose `op` and `name` match.
fn position(plan: &serde_json::Value, op: &str, name: &str) -> usize {
    plan["changes"]["changes"]
        .as_array()
        .unwrap()
        .iter()
        .position(|step| {
            step["op"] == op
                && (step["name"] == name || step["id"].as_str().is_some_and(|id| id == name))
        })
        .unwrap_or_else(|| panic!("no {op} {name} in {plan}"))
}

/// The new index is created after the overload is dropped, so it binds the
/// routine that stays, and the plan passes its rehearsal, applies, verifies
/// clean and leaves nothing to plan. On the base commit the rehearsal refused
/// the drop: the new index was created first and bound the overload.
#[test]
#[ignore = "needs PostgreSQL 18 and 16 and a Docker daemon; set PBPS_TEST_PG_DB, PBPS_TEST_PG_OLD_DB and their scratch images"]
fn a_resolved_new_index_beside_a_departing_routine_is_created_after_its_drop() {
    engines(|server, image| {
        let p = declaring(server, image, "res3222-new");
        let path = p.plan();
        let plan: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        let dropped = position(&plan, "drop_module", "app.f(integer)");
        for index in ["t_e", "t_n"] {
            assert!(
                dropped < position(&plan, "add_index", index),
                "{index}: {plan}"
            );
        }
        p.applies(&path);
        for index in ["t_e", "t_n"] {
            assert_eq!(binds(&p, index), "app.f(numeric)", "{index}");
        }
    });
}
