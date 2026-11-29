//! A resolver-settled plan that adds an index, an exclusion, a unique
//! constraint or a primary key to a parent applies whatever name the engine
//! gives each standing partition's copy (#3079, DEC-3079.1). In each positive
//! case the scratch gives a new copy a name the target gives to something else.
use super::resolved_attach3075::{PARENT, Project, SECOND, engines};
use super::{code, on_server, stderr, stdout, text_of};
use std::path::Path;

/// A second standing partition of `app.ev`.
const THIRD: &str = "CREATE TABLE app.p2 PARTITION OF app.ev FOR VALUES FROM (20) TO (30)";

/// Two more partitioned tables: the plan leaves `app.log` alone, and adds a
/// check to `app.aud` and no index.
const OTHERS: &str = "CREATE TABLE app.log (k integer NOT NULL) PARTITION BY RANGE (k); \
    CREATE TABLE app.log_1 PARTITION OF app.log FOR VALUES FROM (0) TO (10); \
    CREATE TABLE app.aud (k integer NOT NULL) PARTITION BY RANGE (k); \
    CREATE INDEX aud_k ON app.aud (k); \
    CREATE TABLE app.aud_1 PARTITION OF app.aud FOR VALUES FROM (0) TO (10)";

const CHECK: &str = "ALTER TABLE app.aud ADD CONSTRAINT aud_ck CHECK (k >= 0)";

/// Sorts before the standing `ev_e`, and its copies are named after the same
/// thing, so the scratch gives it the name the standing copy has on the target.
const ADD: &str = "CREATE INDEX ev_add ON app.ev ((m * 2))";

#[test]
#[ignore = "needs PostgreSQL 18 and 16 and a Docker daemon; set PBPS_TEST_PG_DB, PBPS_TEST_PG_OLD_DB and their scratch images"]
fn a_resolved_parent_index_applies_where_the_engine_names_a_copy_otherwise() {
    engines(|server, image| {
        let p = Project::new(server, image, "res3079-add", &[PARENT, SECOND, THIRD], ADD);
        p.applies(&p.plan());
        for partition in ["p1", "p2"] {
            for (index, parent) in [("expr_idx", "app.ev_e"), ("expr_idx1", "app.ev_add")] {
                let index = format!("{partition}_{index}");
                assert_eq!(p.parent_of(&index), parent, "{index}");
            }
        }
    });
}

/// PostgreSQL 16 takes no exclusion on a partitioned table.
#[test]
#[ignore = "needs PostgreSQL 18 and a Docker daemon; set PBPS_TEST_PG_DB and its scratch image"]
fn a_resolved_parent_exclusion_applies_where_the_engine_names_a_copy_otherwise() {
    let read = |variable| std::env::var(variable).expect(variable);
    let (server, image) = (read("PBPS_TEST_PG_DB"), read("PBPS_TEST_PG_SCRATCH_IMAGE"));
    let excludes = |name: &str| {
        format!(
            "ALTER TABLE app.ev ADD CONSTRAINT {name} \
             EXCLUDE USING btree (k WITH =, (id + 1) WITH =)"
        )
    };
    let (standing, added) = (excludes("ev_z"), excludes("ev_a"));
    let p = Project::new(
        &server,
        &image,
        "res3079-excl",
        &[PARENT, SECOND, &standing],
        &added,
    );
    p.applies(&p.plan());
    assert_eq!(p.parent_of("p1_k_expr_excl"), "app.ev_z");
    assert_eq!(p.parent_of("p1_k_expr_excl1"), "app.ev_a");
}

/// A unique constraint of the parent's over these columns, whose copies are
/// named after them.
fn unique(name: &str) -> String {
    format!("ALTER TABLE app.ev ADD CONSTRAINT {name} UNIQUE (k, m)")
}

const KEY: &str = "ALTER TABLE app.ev ADD CONSTRAINT ev_pk PRIMARY KEY (id, k)";

/// Takes the name off the declared primary key, which leaves it to the engine:
/// it names the parent's `ev_pkey`.
fn unname_key(p: &Project) {
    let path = p.d.dir.join("schema/app.ev.yml");
    let tree = std::fs::read_to_string(&path).unwrap();
    let unnamed = tree.replacen("  name: ev_pk\n", "", 1);
    assert_ne!(unnamed, tree, "the key was not unnamed:\n{tree}");
    std::fs::write(&path, unnamed).unwrap();
}

#[test]
#[ignore = "needs PostgreSQL 18 and 16 and a Docker daemon; set PBPS_TEST_PG_DB, PBPS_TEST_PG_OLD_DB and their scratch images"]
fn a_resolved_parent_key_applies_where_the_engine_names_a_copy_otherwise() {
    engines(|server, image| {
        let (standing, added) = (unique("ev_z"), unique("ev_a"));
        let before = [PARENT, SECOND, &standing];
        let p = Project::new(server, image, "res3079-uq", &before, &added);
        p.applies(&p.plan());
        assert_eq!(p.parent_of("p1_k_m_key"), "app.ev_z");
        assert_eq!(p.parent_of("p1_k_m_key1"), "app.ev_a");
        // A table has one primary key, so what takes its copy's name on the
        // target is a relation nobody declares.
        for (slug, named, key) in [
            ("res3079-pk", true, "app.ev_pk"),
            ("res3079-pkey", false, "app.ev_pkey"),
        ] {
            let p = Project::new(server, image, slug, &[PARENT, SECOND], KEY);
            if !named {
                unname_key(&p);
            }
            on_server(p.connection(), "CREATE TABLE app.p1_pkey (x integer)");
            p.applies(&p.plan());
            assert_eq!(p.parent_of("p1_pkey1"), key, "{slug}");
        }
    });
}

/// Applies `plan` while `made` runs, where `there` holds, from the plan's own
/// `tag` statement and so after the opening check. It is refused as `why`, and
/// `added`, the relation the plan would add, is not left behind.
pub(super) fn refused_beside(
    p: &Project,
    plan: &Path,
    tag: &str,
    (there, made): (&str, &str),
    why: &str,
    added: &str,
) {
    on_server(
        p.connection(),
        &format!(
            "CREATE FUNCTION public.stray3079() RETURNS event_trigger \
             LANGUAGE plpgsql AS $$ BEGIN IF {there} THEN {made}; END IF; END $$; \
             CREATE EVENT TRIGGER stray3079 ON ddl_command_end \
               WHEN TAG IN ('{tag}') EXECUTE FUNCTION public.stray3079()"
        ),
    );
    let output = p.apply(plan);
    assert_ne!(code(&output), 0, "{made}: {}", stdout(&output));
    assert!(stderr(&output).contains(why), "{made}: {}", stderr(&output));
    let left = format!("SELECT coalesce(to_regclass('{added}')::text, '')");
    assert_eq!(text_of(p.connection(), &left), "", "{made}");
    on_server(
        p.connection(),
        "DROP EVENT TRIGGER stray3079; DROP FUNCTION public.stray3079()",
    );
}

fn arrived(copy: &str, of: &str) -> String {
    format!("pg_depend P(app.{copy}, app.{of}) arrived, and no change of the plan owns it")
}

/// A primary key the engine names is found among the parent's keys, and a
/// standing unique constraint of the parent's is not taken for it.
#[test]
#[ignore = "needs PostgreSQL 18 and 16 and a Docker daemon; set PBPS_TEST_PG_DB, PBPS_TEST_PG_OLD_DB and their scratch images"]
fn a_resolved_unnamed_parent_key_still_refuses_a_standing_keys_copy() {
    engines(|server, image| {
        let standing = unique("ev_z");
        let before = [PARENT, SECOND, &standing];
        let p = Project::new(server, image, "res3079-other", &before, KEY);
        unname_key(&p);
        let plan = p.plan();
        refused_beside(
            &p,
            &plan,
            "ALTER TABLE",
            (
                "to_regclass('app.p1_k_m_key') IS NOT NULL",
                "ALTER INDEX app.p1_k_m_key RENAME TO p1_moved",
            ),
            &arrived("p1_moved", "ev_z"),
            "app.ev_pkey",
        );
        p.applies(&plan);
    });
}

/// What no addition of the plan explains is refused while it runs, on the very
/// partition the addition builds a copy on as on any other.
#[test]
#[ignore = "needs PostgreSQL 18 and 16 and a Docker daemon; set PBPS_TEST_PG_DB, PBPS_TEST_PG_OLD_DB and their scratch images"]
fn a_resolved_parent_index_still_refuses_what_is_not_its_copy() {
    engines(|server, image| {
        let change = format!("{ADD}; {CHECK}");
        let before = [PARENT, SECOND, OTHERS];
        let p = Project::new(server, image, "res3079-stray", &before, &change);
        let plan = p.plan();
        let moved = |table: &str| format!("app.{table} is not what the plan was approved over");
        for (there, made, why) in [
            // An index of its own, on a partition no change touches and on one
            // the addition builds a copy on: neither has a `P`, and the
            // read-back refuses it.
            (
                "to_regclass('app.stray') IS NULL",
                "CREATE INDEX stray ON app.log_1 (k)",
                moved("log_1"),
            ),
            (
                "to_regclass('app.stray') IS NULL",
                "CREATE INDEX stray ON app.p1 (id)",
                moved("p1"),
            ),
            // A standing copy under a name the seal does not hold, which only
            // the closing check meets: of another index of the same parent, and
            // under a parent the plan adds no index to.
            (
                "to_regclass('app.p1_m_idx') IS NOT NULL",
                "ALTER INDEX app.p1_m_idx RENAME TO p1_moved",
                arrived("p1_moved", "ev_m"),
            ),
            (
                "to_regclass('app.aud_1_k_idx') IS NOT NULL",
                "ALTER INDEX app.aud_1_k_idx RENAME TO aud_moved",
                arrived("aud_moved", "aud_k"),
            ),
        ] {
            refused_beside(&p, &plan, "CREATE INDEX", (there, made), &why, "app.ev_add");
        }
        p.applies(&plan);
    });
}
