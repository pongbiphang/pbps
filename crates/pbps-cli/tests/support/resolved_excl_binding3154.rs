//! An exclusion constraint's expression gets a binding verdict as an index's
//! does (#3154, DEC-3154.1): a routine that arrives or leaves rebinds it by
//! replacing the constraint, and one only the target holds, which the new
//! constraint would bind, refuses the plan.
use super::resolved_attach3075::{Project, engines};
use super::{on_server, stderr, stdout, succeeds, text_of};

/// An ordinary table, the routine its expressions call, and a standing
/// expression index elsewhere, which makes a plan that also adds a column one
/// only the resolver can settle.
const BASE: &str = "CREATE SCHEMA app; \
    CREATE FUNCTION app.f(numeric) RETURNS integer LANGUAGE sql IMMUTABLE \
      RETURN $1::integer; \
    CREATE TABLE app.t (id integer NOT NULL, k integer NOT NULL); \
    CREATE TABLE app.u (id integer NOT NULL); \
    CREATE INDEX u_e ON app.u ((id + 7))";

const COLUMN: &str = "ALTER TABLE app.u ADD COLUMN z integer";

const KEY: &str = "ALTER TABLE app.t ADD CONSTRAINT t_a EXCLUDE USING btree \
    (k WITH =, (app.f(id)) WITH =)";

const PREDICATE: &str = "ALTER TABLE app.t ADD CONSTRAINT t_a EXCLUDE USING btree \
    (k WITH =) WHERE (app.f(id) > 0)";

const INDEX: &str = "CREATE INDEX t_e ON app.t ((app.f(id)))";

/// The overload `app.f(id)` binds in place of `app.f(numeric)` once it exists.
const OVERLOAD: &str = "CREATE FUNCTION app.f(integer) RETURNS integer LANGUAGE sql \
    IMMUTABLE RETURN $1 + 100";

/// [`OVERLOAD`] as a declaration, in the spelling a pull writes.
const OVERLOAD_FILE: &str = "schema/app.f%28integer%29.function.yml";
const OVERLOAD_DECLARATION: &str = "function: app.f(integer)\npublic_execute: true\n\n\
    definition: |-\n  (integer)\n   RETURNS integer\n   LANGUAGE sql\n   IMMUTABLE\n  \
    RETURN ($1 + 100)\n";

/// A project whose declarations add `objects` to the table. A pull spells each
/// call with the cast the engine bound, which would pin it to one overload; a
/// person declares the call.
fn declaring(server: &str, image: &str, slug: &str, objects: &str) -> Project {
    let change = format!("{objects}; {COLUMN}");
    let p = Project::new(server, image, slug, &[BASE], &change);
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

/// How many steps of the plan drop and add the object of this name.
fn replaces(plan: &std::path::Path, name: &str) -> (usize, usize) {
    let plan: serde_json::Value = serde_json::from_slice(&std::fs::read(plan).unwrap()).unwrap();
    let steps = plan["changes"]["changes"].as_array().unwrap();
    let count = |drop: bool| {
        steps
            .iter()
            .filter(|step| step["name"] == name)
            .filter(|step| match step["op"].as_str().unwrap() {
                "set_exclusion" => step["to"].is_null() == drop,
                "drop_index" => drop,
                "add_index" => !drop,
                _ => false,
            })
            .count()
    };
    (count(true), count(false))
}

/// Deploys the declared objects, then declares the overload their calls bind in
/// place of the routine they bound, then takes it away again from a table with
/// one such object. Each plan applies, leaves the database as declared, and each
/// object is bound as a fresh creation of the declarations would bind it.
#[test]
#[ignore = "needs PostgreSQL 18 and 16 and a Docker daemon; set PBPS_TEST_PG_DB, PBPS_TEST_PG_OLD_DB and their scratch images"]
fn a_resolved_exclusion_is_rebound_as_an_index_is_when_its_routine_changes() {
    let deferrable = format!("{KEY} DEFERRABLE INITIALLY DEFERRED; {INDEX}");
    engines(|server, image| {
        for (slug, objects, names) in [
            ("res3154-key", KEY, &["t_a"][..]),
            ("res3154-where", PREDICATE, &["t_a"][..]),
            // Beside the index the same routine decides.
            ("res3154-both", deferrable.as_str(), &["t_a", "t_e"][..]),
        ] {
            let p = declaring(server, image, slug, objects);
            // Nothing binds differently yet: the plan adds each object once.
            let added = p.plan();
            for name in names {
                assert_eq!(replaces(&added, name), (0, 1), "{slug} {name}");
            }
            p.applies(&added);
            let bound = |routine: &str| {
                for name in names {
                    assert_eq!(binds(&p, name), routine, "{slug} {name}");
                }
            };
            bound("app.f(numeric)");

            std::fs::write(p.d.dir.join(OVERLOAD_FILE), OVERLOAD_DECLARATION).unwrap();
            let arrived = p.plan();
            for name in names {
                assert_eq!(replaces(&arrived, name), (1, 1), "{slug} {name}");
            }
            p.applies(&arrived);
            bound("app.f(integer)");

            // Of two objects on a dropped routine, one is recreated ahead of
            // the drop, two indexes alike: an order this does not pin.
            if names.len() > 1 {
                continue;
            }
            std::fs::remove_file(p.d.dir.join(OVERLOAD_FILE)).unwrap();
            let left = p.plan();
            for name in names {
                assert_eq!(replaces(&left, name), (1, 1), "{slug} {name}");
            }
            p.applies(&left);
            bound("app.f(numeric)");
        }
    });
}

/// A rename of the table replaces what the resolver rebinds on it ahead of the
/// rename, an exclusion as an index, whether or not a routine moved too.
#[test]
#[ignore = "needs PostgreSQL 18 and 16 and a Docker daemon; set PBPS_TEST_PG_DB, PBPS_TEST_PG_OLD_DB and their scratch images"]
fn a_resolved_rename_replaces_a_tables_exclusion_as_it_does_its_index() {
    let both = format!("{KEY}; {INDEX}");
    engines(|server, image| {
        for (slug, objects, name, arrives) in [
            ("res3154-ren", KEY, "t_a", false),
            ("res3154-ren-both", both.as_str(), "t_a", true),
            ("res3154-ren-index", INDEX, "t_e", false),
        ] {
            let p = declaring(server, image, slug, objects);
            p.applies(&p.plan());
            let schema = p.d.dir.join("schema");
            let declared = std::fs::read_to_string(schema.join("app.t.yml")).unwrap();
            let renamed = declared.replace("table: app.t\n", "table: app.t2\n");
            assert_ne!(renamed, declared);
            std::fs::remove_file(schema.join("app.t.yml")).unwrap();
            std::fs::write(schema.join("app.t2.yml"), renamed).unwrap();
            if arrives {
                std::fs::write(p.d.dir.join(OVERLOAD_FILE), OVERLOAD_DECLARATION).unwrap();
            }
            succeeds(p.d.run(&["rename-table", "app.t", "app.t2"]));
            let plan = p.plan();
            assert_eq!(replaces(&plan, name), (1, 1), "{slug}");
            p.applies_allowing(&plan, "destructive,constraint,rename");
            let routine = if arrives {
                "app.f(integer)"
            } else {
                "app.f(numeric)"
            };
            assert_eq!(binds(&p, name), routine, "{slug}");
        }
    });
}

/// A new exclusion binds against the target's routines. One only the target
/// holds, which its call would bind, refuses the plan, as it does for an index,
/// and nothing is written to be applied.
#[test]
#[ignore = "needs PostgreSQL 18 and 16 and a Docker daemon; set PBPS_TEST_PG_DB, PBPS_TEST_PG_OLD_DB and their scratch images"]
fn a_resolved_exclusion_that_would_bind_an_unmanaged_routine_is_refused_at_plan() {
    engines(|server, image| {
        for (slug, object, name) in [
            ("res3154-stray", KEY, "t_a"),
            ("res3154-stray-where", PREDICATE, "t_a"),
            ("res3154-stray-index", INDEX, "t_e"),
        ] {
            let p = declaring(server, image, slug, object);
            on_server(p.connection(), OVERLOAD);
            succeeds(p.d.run(&["plan"]));
            p.d.commit();
            let path = p.d.dir.join("plan.json");
            let refused = p.run(&["plan", "--env", "prod", "--out", path.to_str().unwrap()]);
            let said = format!("{}{}", stdout(&refused), stderr(&refused));
            assert!(!refused.status.success(), "{slug}: {said}");
            let named = format!(
                "routine app.f(pg_catalog.int4) on the target is not in the resolver's \
                 externals file, and relation app.{name} could bind it"
            );
            assert!(said.contains(&named), "{slug}: {said}");
            assert!(!path.exists(), "{slug}");
        }
    });
}
