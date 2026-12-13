//! A resolved plan may newly refer to any collation the target holds, on any
//! surface, and one the target lacks is refused by name (#3515, DEC-3515.1).
use super::resolved_attach3075::{Project, engines};
use super::{on_server, stderr, stdout, text_of};

/// The overload `app.g(integer)` arriving beside a view over `app.g(numeric)`
/// makes a plan one only the resolver can settle.
const BASE: &str = "CREATE SCHEMA app; \
    CREATE FUNCTION app.g(x numeric) RETURNS numeric LANGUAGE sql IMMUTABLE \
      RETURN x; \
    CREATE TABLE app.t (id integer NOT NULL, name text); \
    CREATE VIEW app.v AS SELECT app.g(id) AS x FROM app.t";

const OVERLOAD: &str = "CREATE FUNCTION app.g(x integer) RETURNS integer LANGUAGE sql \
    IMMUTABLE RETURN x";

/// A collation a person made. pbps creates none, so scratch gets it from the
/// externals file.
const USER: &str = "CREATE SCHEMA ext; CREATE COLLATION ext.mine (provider = icu, locale = 'de')";

/// The collations a statement can newly name: built in under each provider,
/// and a person's own.
const COLLATIONS: [&str; 4] = ["\"POSIX\"", "ucs_basic", "\"en-x-icu\"", "ext.mine"];

/// A project whose scratch is staged with [`USER`], planning `change` beside
/// the arriving overload.
fn project(server: &str, image: &str, slug: &str, before: &str, change: &str) -> Project {
    let change = format!("{change}; {OVERLOAD}");
    let p = Project::new(server, image, slug, &[BASE, USER, before], &change);
    let config = p.d.dir.join("pbps.yml");
    let text = std::fs::read_to_string(&config).unwrap();
    let staged = text.replace(
        "pull: never\n",
        "pull: never\n    externals: externals.sql\n",
    );
    assert_ne!(staged, text);
    std::fs::write(config, staged).unwrap();
    std::fs::write(p.d.dir.join("externals.sql"), format!("{USER};\n")).unwrap();
    p
}

fn check(collation: &str) -> String {
    format!("ALTER TABLE app.t ADD CONSTRAINT ck CHECK ((name COLLATE {collation}) < 'z')")
}

fn defines(p: &Project, sql: &str, collation: &str) {
    let definition = text_of(p.connection(), sql);
    assert!(
        definition.contains(&format!("COLLATE {collation}")),
        "{definition}"
    );
}

const CHECK_DEFINITION: &str = "SELECT pg_get_constraintdef(oid) FROM pg_constraint \
    WHERE conrelid = 'app.t'::regclass AND conname = 'ck'";

#[test]
#[ignore = "needs PostgreSQL 18 and 16 and a Docker daemon; set PBPS_TEST_PG_DB, PBPS_TEST_PG_OLD_DB and their scratch images"]
fn a_resolved_check_can_move_to_a_collation_nothing_on_the_target_used() {
    engines(|server, image| {
        let change = format!(
            "ALTER TABLE app.t DROP CONSTRAINT ck; {}",
            check("\"POSIX\"")
        );
        let p = project(server, image, "res3515-move", &check("\"C\""), &change);
        p.applies(&p.plan());
        defines(&p, CHECK_DEFINITION, "\"POSIX\"");
    });
}

#[test]
#[ignore = "needs PostgreSQL 18 and 16 and a Docker daemon; set PBPS_TEST_PG_DB, PBPS_TEST_PG_OLD_DB and their scratch images"]
fn a_resolved_plan_may_newly_name_a_collation_on_any_surface() {
    engines(|server, image| {
        // Each plan names three different collations, one a surface, so no
        // surface's reading serves another's; the four plans give every
        // surface every collation.
        for first in 0..COLLATIONS.len() {
            let [ck, index, view] = [0, 1, 2].map(|by| COLLATIONS[(first + by) % COLLATIONS.len()]);
            let change = format!(
                "{}; CREATE INDEX i ON app.t (id) WHERE (name COLLATE {index}) < 'z'; \
                 CREATE VIEW app.w AS SELECT (name COLLATE {view}) < 'z' AS b FROM app.t",
                check(ck)
            );
            let slug = format!("res3515-add{first}");
            let p = project(server, image, &slug, "SELECT 1", &change);
            p.applies(&p.plan());
            defines(&p, CHECK_DEFINITION, ck);
            defines(&p, "SELECT pg_get_indexdef('app.i'::regclass)", index);
            defines(&p, "SELECT pg_get_viewdef('app.w'::regclass)", view);
        }
    });
}

#[test]
#[ignore = "needs PostgreSQL 18 and 16 and a Docker daemon; set PBPS_TEST_PG_DB, PBPS_TEST_PG_OLD_DB and their scratch images"]
fn a_resolved_plan_naming_a_collation_the_target_lacks_is_refused_by_name() {
    engines(|server, image| {
        for (slug, collation, drop, named) in [
            // One of the engine's own that this target no longer has, though
            // scratch does.
            (
                "res3515-icu",
                "\"en-x-icu\"",
                "DROP COLLATION pg_catalog.\"en-x-icu\"",
                "target capture cannot cover pg_collation \
                 [\"pg_catalog\", \"en-x-icu\", \"-1\"]",
            ),
            // A person's, which the externals file stages and the target
            // does not hold.
            (
                "res3515-user",
                "ext.mine",
                "DROP COLLATION ext.mine",
                "the externals file created collation ext.mine, which the target does not have",
            ),
        ] {
            let p = project(server, image, slug, "SELECT 1", &check(collation));
            on_server(p.connection(), drop);
            p.d.run(&["plan"]);
            p.d.commit();
            let path = p.d.dir.join("plan.json");
            let refused = p.run(&["plan", "--env", "prod", "--out", path.to_str().unwrap()]);
            let said = format!("{}{}", stdout(&refused), stderr(&refused));
            assert!(!refused.status.success(), "{slug}: {said}");
            assert!(said.contains(named), "{slug}: {said}");
            assert!(!said.contains("this is a bug in pbps"), "{slug}: {said}");
            assert!(!path.exists(), "{slug}");
        }
    });
}
