//! A resolver-settled plan that adds a deferrable exclusion constraint to a
//! standing partitioned parent applies on PostgreSQL 18, with the trigger the
//! engine rechecks the parent's constraint by, and each partition's copy of it
//! (#3126, DEC-3127.1). PostgreSQL 16 takes no such constraint.
use super::resolved_attach3075::Project;
use super::resolved_parent_add3079::refused_beside;
use super::{code, on_server, scalar, stderr, stdout, text_of};
use crate::cli_helpers::plan_and_commit;

/// A partitioned `app.ev` with one partition and an expression index, which
/// makes a change on it one only the resolver can settle.
const PARTITIONED: &str = "CREATE SCHEMA app; \
    CREATE TABLE app.ev (id integer NOT NULL, k integer NOT NULL, m integer) \
      PARTITION BY RANGE (k); \
    CREATE INDEX ev_e ON app.ev ((m + 5)); \
    CREATE TABLE app.p1 PARTITION OF app.ev FOR VALUES FROM (10) TO (20)";

const SECOND: &str = "CREATE TABLE app.p2 PARTITION OF app.ev FOR VALUES FROM (20) TO (30)";

/// An exclusion constraint of the parent's, with `timing` after its keys.
fn excludes(name: &str, timing: &str) -> String {
    format!(
        "ALTER TABLE app.ev ADD CONSTRAINT {name} \
         EXCLUDE USING btree (k WITH =, (id + 1) WITH =) {timing}"
    )
}

/// The server and scratch image of one pinned major, by its variables' names.
fn major(server: &str, image: &str) -> (String, String) {
    let read = |variable: &str| std::env::var(variable).expect(variable);
    (read(server), read(image))
}

fn newest() -> (String, String) {
    major("PBPS_TEST_PG_DB", "PBPS_TEST_PG_SCRATCH_IMAGE")
}

/// How many recheck triggers stand: the engine makes one for a deferrable
/// constraint of the parent's and one for each partition's copy of it.
fn rechecks(p: &Project) -> i64 {
    scalar(
        p.connection(),
        "SELECT count(*) FROM pg_trigger \
         WHERE tgfoid = 'pg_catalog.unique_key_recheck'::regproc",
    )
}

#[test]
#[ignore = "needs PostgreSQL 18 and a Docker daemon; set PBPS_TEST_PG_DB and its scratch image"]
fn a_resolved_deferrable_exclusion_applies_on_a_standing_partitioned_parent() {
    let (server, image) = newest();
    for (slug, timing) in [
        ("res3126-add", "DEFERRABLE"),
        ("res3126-later", "DEFERRABLE INITIALLY DEFERRED"),
    ] {
        let added = excludes("ev_a", timing);
        let p = Project::new(&server, &image, slug, &[PARTITIONED], &added);
        p.applies(&p.plan());
        assert_eq!(rechecks(&p), 2, "{slug}");
    }
    // A standing constraint's copies hold the names the engine chooses first,
    // although the added one sorts before it: on the target a copy's name does
    // not follow the declarations' order (DEC-3079.1).
    let (standing, added) = (
        excludes("ev_z", "DEFERRABLE"),
        excludes("ev_a", "DEFERRABLE"),
    );
    let before = [PARTITIONED, SECOND, &standing];
    let p = Project::new(&server, &image, "res3126-two", &before, &added);
    p.applies(&p.plan());
    assert_eq!(rechecks(&p), 6);
    for partition in ["p1", "p2"] {
        for (index, parent) in [("k_expr_excl", "app.ev_z"), ("k_expr_excl1", "app.ev_a")] {
            let index = format!("{partition}_{index}");
            assert_eq!(p.parent_of(&index), parent, "{index}");
        }
    }
}

/// The same declaration against PostgreSQL 16 never reaches apply. With a
/// resolver the scratch is asked first and refuses to build it; without one
/// the version check refuses it.
#[test]
#[ignore = "needs PostgreSQL 16 and a Docker daemon; set PBPS_TEST_PG_OLD_DB and its scratch image"]
fn a_deferrable_exclusion_on_a_partitioned_parent_is_refused_at_plan_on_16() {
    let (server, image) = major("PBPS_TEST_PG_OLD_DB", "PBPS_TEST_PG_OLD_SCRATCH_IMAGE");
    // The engine cannot be asked to hold what is declared, so it is declared
    // by hand.
    let p = Project::new(&server, &image, "res3126-old", &[PARTITIONED], "SELECT 1");
    let path = p.d.dir.join("schema/app.ev.yml");
    let tree = std::fs::read_to_string(&path).unwrap();
    let declared = tree.replacen(
        "partition_by:",
        "exclude:\n  ev_a:\n    method: btree\n    keys:\n      - column: k\n        \
         operator: =\n      - expression: (id + 1)\n        operator: =\n    \
         deferrable: true\n\npartition_by:",
        1,
    );
    assert_ne!(declared, tree, "nothing was declared:\n{tree}");
    std::fs::write(&path, declared).unwrap();
    plan_and_commit(&p.d);

    let plan = p.d.dir.join("plan.json");
    let refused = |why: &[&str]| {
        let output = p.run(&["plan", "--env", "prod", "--out", plan.to_str().unwrap()]);
        assert_ne!(code(&output), 0, "{}", stdout(&output));
        for part in why {
            assert!(stderr(&output).contains(part), "{}", stderr(&output));
        }
        assert!(!plan.exists(), "{}", stderr(&output));
    };
    refused(&[
        "scratch could not create exclusion constraint ev_a on app.ev",
        "0A000 exclusion constraints are not supported on partitioned tables",
    ]);
    let config = p.d.dir.join("pbps.yml");
    let selected = std::fs::read_to_string(&config).unwrap();
    let unselected = selected.replacen("    resolve_with: scratch\n", "", 1);
    assert_ne!(unselected, selected, "no resolver to drop:\n{selected}");
    std::fs::write(&config, unselected).unwrap();
    p.d.commit();
    refused(&[
        "app.ev: an exclusion constraint on a partitioned table needs PostgreSQL 18 or later",
    ]);
    assert_eq!(
        text_of(
            p.connection(),
            "SELECT coalesce(to_regclass('app.ev_a')::text, '')"
        ),
        ""
    );
}

/// Crediting the parent's constraint its triggers credits nothing else: a
/// trigger another session makes during apply, on the parent or on its
/// partition, is still refused by the closing check.
#[test]
#[ignore = "needs PostgreSQL 18 and a Docker daemon; set PBPS_TEST_PG_DB and its scratch image"]
fn a_resolved_partitioned_deferrable_exclusion_still_refuses_a_trigger_it_does_not_make() {
    const NOOP: &str = "CREATE FUNCTION public.noop3126() RETURNS trigger LANGUAGE plpgsql \
        AS $$ BEGIN RETURN NULL; END $$";
    let (server, image) = newest();
    let added = excludes("ev_a", "DEFERRABLE");
    let p = Project::new(&server, &image, "res3126-stray", &[PARTITIONED], &added);
    on_server(p.connection(), NOOP);
    let plan = p.plan();
    for table in ["app.ev", "app.p1"] {
        let made = format!(
            "CREATE CONSTRAINT TRIGGER stray3126 AFTER INSERT ON {table} DEFERRABLE \
             FOR EACH ROW EXECUTE FUNCTION public.noop3126()"
        );
        refused_beside(
            &p,
            &plan,
            "ALTER TABLE",
            (
                "to_regclass('app.ev_a') IS NOT NULL AND NOT EXISTS \
                 (SELECT 1 FROM pg_trigger WHERE tgname = 'stray3126')",
                &made,
            ),
            &format!("pg_trigger stray3126({table}) arrived, and no change of the plan owns it"),
            "app.ev_a",
        );
    }
    p.applies(&plan);
}
