//! A plan that creates or rebuilds a surface that binds routines is one the
//! resolver settles when one is selected (#3206, DEC-3206.1): the new object
//! binds against the target's routines, so a routine only the target holds,
//! which its call would bind, refuses the plan at planning, as it does when the
//! plan has another change to resolve. One plan per kind of surface, on both
//! pinned engines.
use super::resolved_attach3075::{Project, engines};
use super::resolved_excl_binding3154::{
    BASE, INDEX, KEY, OVERLOAD, OVERLOAD_DECLARATION, OVERLOAD_FILE, declared,
};
use super::{on_server, stderr, stdout, succeeds, text_of};

/// One plan that only creates, or rebuilds, a surface that calls `app.f`.
struct Kind {
    slug: &'static str,
    before: &'static [&'static str],
    change: &'static str,
    /// What the engine recorded the new object as calling.
    bound: &'static str,
}

const OF_INDEX: &str = "SELECT coalesce(string_agg(refobjid::regprocedure::text, ', '), '') \
    FROM pg_depend WHERE classid = 'pg_class'::regclass AND objid = 'app.t_e'::regclass \
    AND refclassid = 'pg_proc'::regclass";

const KINDS: [Kind; 7] = [
    Kind {
        slug: "res3206-index",
        before: &[BASE],
        change: INDEX,
        bound: OF_INDEX,
    },
    Kind {
        slug: "res3206-key",
        before: &[BASE],
        change: KEY,
        bound: "SELECT coalesce(string_agg(refobjid::regprocedure::text, ', '), '') \
            FROM pg_depend WHERE classid = 'pg_class'::regclass \
            AND objid = 'app.t_a'::regclass AND refclassid = 'pg_proc'::regclass",
    },
    Kind {
        slug: "res3206-where",
        before: &[BASE],
        change: "ALTER TABLE app.t ADD CONSTRAINT t_a EXCLUDE USING btree (k WITH =) \
            WHERE (app.f(id) > 0)",
        bound: "SELECT coalesce(string_agg(refobjid::regprocedure::text, ', '), '') \
            FROM pg_depend WHERE classid = 'pg_class'::regclass \
            AND objid = 'app.t_a'::regclass AND refclassid = 'pg_proc'::regclass",
    },
    // A standing expression index the declarations change: rebuilt, not added.
    Kind {
        slug: "res3206-rebuilt",
        before: &[BASE, INDEX],
        change: "DROP INDEX app.t_e; CREATE INDEX t_e ON app.t ((app.f(id)), id)",
        bound: OF_INDEX,
    },
    Kind {
        slug: "res3206-check",
        before: &[BASE],
        change: "ALTER TABLE app.t ADD CONSTRAINT t_c CHECK (app.f(id) > 0)",
        bound: "SELECT coalesce(string_agg(d.refobjid::regprocedure::text, ', '), '') \
            FROM pg_depend d JOIN pg_constraint c ON c.oid = d.objid \
            WHERE d.classid = 'pg_constraint'::regclass AND c.conname = 't_c' \
            AND d.refclassid = 'pg_proc'::regclass",
    },
    Kind {
        slug: "res3206-default",
        before: &[BASE],
        change: "ALTER TABLE app.t ADD COLUMN d integer DEFAULT app.f(1)",
        bound: "SELECT coalesce(string_agg(d.refobjid::regprocedure::text, ', '), '') \
            FROM pg_depend d JOIN pg_attrdef a ON a.oid = d.objid \
            WHERE d.classid = 'pg_attrdef'::regclass AND d.refclassid = 'pg_proc'::regclass \
            AND a.adrelid = 'app.t'::regclass",
    },
    Kind {
        slug: "res3206-view",
        before: &[BASE],
        change: "CREATE VIEW app.v AS SELECT app.f(id) AS x FROM app.t",
        bound: "SELECT coalesce(string_agg(d.refobjid::regprocedure::text, ', '), '') \
            FROM pg_depend d JOIN pg_rewrite r ON r.oid = d.objid \
            WHERE d.classid = 'pg_rewrite'::regclass AND r.ev_class = 'app.v'::regclass \
            AND d.refclassid = 'pg_proc'::regclass",
    },
];

/// The connected plan of the project to `plan.json`, with its outcome.
fn planned(p: &Project) -> (std::process::Output, std::path::PathBuf) {
    // A drop or a meeting says what it must offline first.
    succeeds(p.d.run(&["plan"]));
    p.d.commit();
    let path = p.d.dir.join("plan.json");
    let out = p.run(&["plan", "--env", "prod", "--out", path.to_str().unwrap()]);
    (out, path)
}

fn analysis_of(path: &std::path::Path) -> String {
    let plan: serde_json::Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    plan["analysis"]["kind"].as_str().unwrap().to_owned()
}

/// Nothing else is on the plan, so nothing the target keeps asks the resolver.
/// The target also holds `app.f(integer)`, which the declarations do not: the
/// plan is refused at planning, naming it, and nothing is written to be applied.
#[test]
#[ignore = "needs PostgreSQL 18 and 16 and a Docker daemon; set PBPS_TEST_PG_DB, PBPS_TEST_PG_OLD_DB and their scratch images"]
fn a_surface_the_plan_creates_beside_a_target_only_routine_is_refused_at_plan() {
    engines(|server, image| {
        for Kind {
            slug,
            before,
            change,
            ..
        } in KINDS
        {
            let p = declared(server, image, slug, before, change);
            on_server(p.connection(), OVERLOAD);
            let (refused, path) = planned(&p);
            let said = format!("{}{}", stdout(&refused), stderr(&refused));
            assert!(!refused.status.success(), "{slug}: {said}");
            let named = "routine app.f(pg_catalog.int4) on the target is not in the \
                         resolver's externals file";
            assert!(said.contains(named), "{slug}: {said}");
            assert!(!path.exists(), "{slug}");
        }
    });
}

/// The same plans with no stray routine: the resolver settles them, they apply
/// and verify clean, and the object calls the declared routine.
#[test]
#[ignore = "needs PostgreSQL 18 and 16 and a Docker daemon; set PBPS_TEST_PG_DB, PBPS_TEST_PG_OLD_DB and their scratch images"]
fn a_surface_the_plan_creates_with_no_stray_routine_is_resolved_and_applies() {
    engines(|server, image| {
        for Kind {
            slug,
            before,
            change,
            bound,
        } in KINDS
        {
            let p = declared(server, image, &format!("{slug}-clean"), before, change);
            // `plan` holds the analysis to resolved: it was no longer ordinary.
            p.applies(&p.plan());
            assert_eq!(text_of(p.connection(), bound), "app.f(numeric)", "{slug}");
        }
    });
}

/// A plan that creates no surface that binds anything, such as a plain index,
/// asks nothing of the resolver, a stray routine or not.
#[test]
#[ignore = "needs PostgreSQL 18 and 16 and a Docker daemon; set PBPS_TEST_PG_DB, PBPS_TEST_PG_OLD_DB and their scratch images"]
fn a_plan_that_creates_no_surface_that_binds_stays_ordinary() {
    engines(|server, image| {
        let p = Project::new(
            server,
            image,
            "res3206-plain",
            &[BASE],
            "CREATE INDEX t_p ON app.t (k)",
        );
        on_server(p.connection(), OVERLOAD);
        let (planned, path) = planned(&p);
        succeeds(planned);
        assert_eq!(analysis_of(&path), "ordinary");
        succeeds(p.apply(&path));
        succeeds(p.run(&["verify", "--env", "prod"]));
    });
}

/// A partitioned table whose one column a plan renames.
const PARTITIONED: &str = "CREATE SCHEMA app; \
    CREATE FUNCTION app.f(numeric) RETURNS integer LANGUAGE sql IMMUTABLE \
      RETURN $1::integer; \
    CREATE TABLE app.ev (k integer NOT NULL, a integer) PARTITION BY RANGE (k); \
    CREATE TABLE app.p1 PARTITION OF app.ev FOR VALUES FROM (0) TO (10)";

/// A partition's own default on that column.
const OVERRIDE: &str = "ALTER TABLE app.p1 ALTER COLUMN a SET DEFAULT app.f(1)";

/// The routine the engine records the partition's default as calling, and the
/// column it stands on.
const OF_OVERRIDE: &str = "SELECT coalesce(string_agg(c.attname || ' ' || \
      d.refobjid::regprocedure::text, ', '), '') \
    FROM pg_attrdef a JOIN pg_attribute c ON c.attrelid = a.adrelid AND c.attnum = a.adnum \
    JOIN pg_depend d ON d.classid = 'pg_attrdef'::regclass AND d.objid = a.oid \
      AND d.refclassid = 'pg_proc'::regclass \
    WHERE a.adrelid = 'app.p1'::regclass";

/// A project whose partition has a default of its own that pbps applied, so
/// the recorded declaration spells the call without the cast the engine binds
/// and a later plan does not rewrite it.
fn overridden(server: &str, image: &str, slug: &str) -> Project {
    let p = declared(server, image, slug, &[PARTITIONED], OVERRIDE);
    p.applies(&p.plan());
    assert_eq!(text_of(p.connection(), OF_OVERRIDE), "a app.f(numeric)");
    p
}

/// Declares `app.ev`'s column `a` as `b`, where the parent declares it and
/// where the partition's override does, and records the rename.
fn rename_column(p: &Project) {
    let path = p.d.dir.join("schema/app.ev.yml");
    let declared = std::fs::read_to_string(&path).unwrap();
    let lines = |name: &str| {
        declared
            .lines()
            .filter(|line| line.trim_start().starts_with(name))
            .count()
    };
    assert_eq!(lines("a:"), 2, "{declared}");
    std::fs::write(&path, declared.replace(" a:", " b:")).unwrap();
    succeeds(p.d.run(&["rename", "app.ev.a", "b"]));
}

/// The engine carries a partition's own default through a rename of its
/// parent's column (DEC-3206.4): the plan creates nothing, so it asks the
/// resolver nothing, a stray routine or not.
#[test]
#[ignore = "needs PostgreSQL 18 and 16 and a Docker daemon; set PBPS_TEST_PG_DB, PBPS_TEST_PG_OLD_DB and their scratch images"]
fn a_renamed_parent_column_carries_a_partitions_default_in_an_ordinary_plan() {
    engines(|server, image| {
        let p = overridden(server, image, "res3206-renamed");
        rename_column(&p);
        on_server(p.connection(), OVERLOAD);
        let (planned, path) = planned(&p);
        succeeds(planned);
        assert_eq!(analysis_of(&path), "ordinary");
        let out = succeeds(p.run(&["plan", "--env", "prod", "--format", "json"]));
        let report: serde_json::Value = serde_json::from_str(&stdout(&out)).unwrap();
        let assessment = &report["data"]["resolver_assessment"];
        assert_eq!(assessment["need"], "not_needed", "{report}");
        assert_eq!(assessment["rebuilt"], 0, "{report}");
        p.applies_allowing(&path, "rename");
        assert_eq!(text_of(p.connection(), OF_OVERRIDE), "b app.f(numeric)");
    });
}

/// The same rename beside an arriving overload the default's call prefers: the
/// resolver follows the default to its new column and rebuilds it, so the
/// partition calls what a fresh build of the declarations would (DEC-3206.4).
#[test]
#[ignore = "needs PostgreSQL 18 and 16 and a Docker daemon; set PBPS_TEST_PG_DB, PBPS_TEST_PG_OLD_DB and their scratch images"]
fn a_renamed_parent_column_rebinds_a_partitions_default_to_an_arriving_overload() {
    engines(|server, image| {
        let p = overridden(server, image, "res3206-rebound");
        rename_column(&p);
        std::fs::write(p.d.dir.join(OVERLOAD_FILE), OVERLOAD_DECLARATION).unwrap();
        p.applies_allowing(&p.plan(), "destructive,constraint,rename");
        assert_eq!(text_of(p.connection(), OF_OVERRIDE), "b app.f(integer)");
    });
}
