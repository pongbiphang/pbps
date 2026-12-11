//! A surface a resolver-settled plan creates for the first time, beside the
//! drop of a routine its closing binding does not name, is created after that
//! drop, as a rebuilt one is. A generated column rebound in place across that
//! drop is left to the rehearsal (#3222, DEC-3222.1).
use super::resolved_attach3075::{Project, engines};
use super::{stderr, stdout, succeeds, text_of};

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

/// [`BASE`] with a stored generated column over the overload in place of the
/// expression index.
const GENERATED: &str = "CREATE SCHEMA app; \
    CREATE FUNCTION app.f(numeric) RETURNS integer LANGUAGE sql IMMUTABLE \
      RETURN $1::integer; \
    CREATE FUNCTION app.f(integer) RETURNS integer LANGUAGE sql IMMUTABLE \
      RETURN $1 + 100; \
    CREATE TABLE app.t (id integer NOT NULL, k integer NOT NULL, \
      g integer GENERATED ALWAYS AS (app.f(id)) STORED); \
    CREATE TABLE app.u (id integer NOT NULL); \
    CREATE INDEX u_e ON app.u ((id + 7))";

/// The overload leaves, and the column's unchanged call binds the routine
/// that stays.
const LEAVE_GENERATED: &str = "ALTER TABLE app.t DROP COLUMN g; \
    DROP FUNCTION app.f(integer); \
    ALTER TABLE app.t ADD COLUMN g integer GENERATED ALWAYS AS (app.f(id)) STORED; \
    ALTER TABLE app.u ADD COLUMN z integer";

/// A project over `base` that declares what `change` makes. A pull spells
/// each call with the cast the engine bound, which would pin it to one
/// overload; a person declares the call.
fn declaring(server: &str, image: &str, slug: &str, base: &str, change: &str) -> Project {
    let p = Project::new(server, image, slug, &[base], change);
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
        let p = declaring(server, image, "res3222-new", BASE, LEAVE);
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

/// A two-argument routine whose default makes it the exact match for
/// `app.f(id)`, the routine that call binds once the default is gone, two
/// expression indexes over the call, and a standing expression index
/// elsewhere, which makes a plan that also adds a column one only the
/// resolver can settle.
const DEFAULTED: &str = "CREATE SCHEMA app; \
    CREATE FUNCTION app.f(numeric) RETURNS integer LANGUAGE sql IMMUTABLE \
      RETURN $1::integer; \
    CREATE FUNCTION app.f(integer, integer DEFAULT 0) RETURNS integer LANGUAGE sql \
      IMMUTABLE RETURN $1 + $2 + 100; \
    CREATE TABLE app.t (id integer NOT NULL, k integer NOT NULL); \
    CREATE INDEX t_a ON app.t ((app.f(id))); \
    CREATE INDEX t_b ON app.t (k, (app.f(id))); \
    CREATE TABLE app.u (id integer NOT NULL); \
    CREATE INDEX u_e ON app.u ((id + 7))";

/// The two-argument routine is rebuilt without its default, which
/// `CREATE OR REPLACE` refuses, the indexes' unchanged call binds the
/// routine that stays, and a new index calls it too.
const DEFAULT_LEAVES: &str = "DROP INDEX app.t_a; \
    DROP INDEX app.t_b; \
    DROP FUNCTION app.f(integer, integer); \
    CREATE FUNCTION app.f(integer, integer) RETURNS integer LANGUAGE sql \
      IMMUTABLE RETURN $1 + $2 + 100; \
    CREATE INDEX t_a ON app.t ((app.f(id))); \
    CREATE INDEX t_b ON app.t (k, (app.f(id))); \
    CREATE INDEX t_n ON app.t ((app.f(id)), k); \
    ALTER TABLE app.u ADD COLUMN z integer";

/// A routine rebuilt under its own signature without the default that let
/// `app.f(id)` reach it: the two indexes torn down around the rebuild are put
/// back after its drop, and the new one is created after it. All three bind
/// `app.f(numeric)`, and the plan passes its rehearsal, applies, verifies
/// clean and leaves nothing to plan. Measured on 16.15 and 18.6, made before
/// the drop they bind the old routine again and the drop is refused (#3222
/// review round 7, finding 1).
#[test]
#[ignore = "needs PostgreSQL 18 and 16 and a Docker daemon; set PBPS_TEST_PG_DB, PBPS_TEST_PG_OLD_DB and their scratch images"]
fn a_resolved_index_off_a_routine_rebuilt_without_its_default_is_put_back_after_its_drop() {
    engines(|server, image| {
        let p = declaring(server, image, "res3222-nodef", DEFAULTED, DEFAULT_LEAVES);
        let path = p.plan();
        let plan: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        let dropped = plan["changes"]["changes"]
            .as_array()
            .unwrap()
            .iter()
            .position(|step| {
                step["op"] == "drop_module"
                    && step["id"]
                        .as_str()
                        .is_some_and(|id| id.replace(' ', "") == "app.f(integer,integer)")
            })
            .unwrap_or_else(|| panic!("no drop of app.f(integer, integer) in {plan}"));
        for index in ["t_a", "t_b", "t_n"] {
            assert!(
                dropped < position(&plan, "add_index", index),
                "{index}: {plan}"
            );
        }
        p.applies(&path);
        for index in ["t_a", "t_b", "t_n"] {
            assert_eq!(binds(&p, index), "app.f(numeric)", "{index}");
        }
    });
}

/// The connected plan of [`LEAVE_GENERATED`], which must be refused: what it
/// said, and that it wrote no plan.
fn refused_generated(server: &str, image: &str, slug: &str) -> String {
    let p = declaring(server, image, slug, GENERATED, LEAVE_GENERATED);
    p.d.run(&["plan"]);
    p.d.commit();
    let path = p.d.dir.join("refused.json");
    let refused = p.run(&["plan", "--env", "prod", "--out", path.to_str().unwrap()]);
    let said = format!("{}{}", stdout(&refused), stderr(&refused));
    assert!(!refused.status.success(), "{slug}: {said}");
    assert!(!path.exists(), "{slug}: {said}");
    said
}

/// The one `SET EXPRESSION` that rebinds the column cannot run on either side
/// of the overload's drop. The opening binding is the one captured when the
/// column was written, so planning cannot tell that without a bind on the
/// target: the plan is not refused there, and the rehearsal runs the rewrite,
/// then refuses the `DROP FUNCTION` it names (DEC-3222.1).
#[test]
#[ignore = "needs PostgreSQL 18 and a Docker daemon; set PBPS_TEST_PG_DB and its scratch image"]
fn a_resolved_generated_rebinding_across_its_routines_drop_is_refused_by_the_rehearsal_on_postgres_18()
 {
    let read = |variable| std::env::var(variable).expect(variable);
    let (server, image) = (read("PBPS_TEST_PG_DB"), read("PBPS_TEST_PG_SCRATCH_IMAGE"));
    let said = refused_generated(&server, &image, "res3222-gen18");
    assert!(
        said.contains("rehearsal scratch rejected") && said.contains("DROP FUNCTION"),
        "{said}"
    );
}

/// PostgreSQL 16 has no `SET EXPRESSION`, so the same plan keeps the refusal
/// it had before this rule.
#[test]
#[ignore = "needs PostgreSQL 16 and a Docker daemon; set PBPS_TEST_PG_OLD_DB and its scratch image"]
fn a_resolved_generated_rebinding_keeps_its_version_refusal_on_postgres_16() {
    let read = |variable| std::env::var(variable).expect(variable);
    let (server, image) = (
        read("PBPS_TEST_PG_OLD_DB"),
        read("PBPS_TEST_PG_OLD_SCRATCH_IMAGE"),
    );
    let said = refused_generated(&server, &image, "res3222-gen16");
    assert!(
        said.contains(
            "generation_support (PostgreSQL): app.t.g: changing a generated column's expression \
             needs PostgreSQL 17 or later"
        ),
        "{said}"
    );
}

/// Negative: a column whose declared text changes, here to the call spelled
/// with the cast a pull writes, is rewritten before the drop and binds the
/// routine that stays then, so the plan is not refused: it passes its
/// rehearsal, applies, verifies clean and leaves nothing to plan.
#[test]
#[ignore = "needs PostgreSQL 18 and a Docker daemon; set PBPS_TEST_PG_DB and its scratch image"]
fn a_resolved_generated_rewrite_that_changes_its_text_applies_across_its_routines_drop_on_postgres_18()
 {
    let read = |variable| std::env::var(variable).expect(variable);
    let (server, image) = (read("PBPS_TEST_PG_DB"), read("PBPS_TEST_PG_SCRATCH_IMAGE"));
    let p = Project::new(
        &server,
        &image,
        "res3222-gentext",
        &[GENERATED],
        LEAVE_GENERATED,
    );
    p.applies_allowing(&p.plan(), "destructive,constraint,narrowing");
    let bound = text_of(
        p.connection(),
        "SELECT string_agg(d.refobjid::regprocedure::text, ', ') \
         FROM pg_depend d JOIN pg_attrdef a ON a.oid = d.objid \
         WHERE d.classid = 'pg_attrdef'::regclass \
         AND d.refclassid = 'pg_proc'::regclass AND a.adrelid = 'app.t'::regclass",
    );
    assert_eq!(bound, "app.f(numeric)");
}

/// A partition's own default over the overload, and a standing expression
/// index elsewhere, which makes a plan that also adds a column one only the
/// resolver can settle.
const PARTITIONED: &str = "CREATE SCHEMA app; \
    CREATE FUNCTION app.f(numeric) RETURNS integer LANGUAGE sql IMMUTABLE \
      RETURN $1::integer; \
    CREATE FUNCTION app.f(integer) RETURNS integer LANGUAGE sql IMMUTABLE \
      RETURN $1 + 100; \
    CREATE TABLE app.p (id integer NOT NULL, k integer NOT NULL) PARTITION BY LIST (id); \
    CREATE TABLE app.p1 PARTITION OF app.p (k DEFAULT app.f(2)) FOR VALUES IN (1); \
    CREATE TABLE app.u (id integer NOT NULL); \
    CREATE INDEX u_e ON app.u ((id + 7))";

/// The overload leaves, and the partition's own default is rewritten in place
/// to the call the pull spells with its cast.
const LEAVE_PARTITIONED: &str = "ALTER TABLE app.p1 ALTER COLUMN k SET DEFAULT app.f(2::numeric); \
    DROP FUNCTION app.f(integer); \
    ALTER TABLE app.u ADD COLUMN z integer";

/// Negative: a partition's own default rewritten in place in one step lets
/// the overload go and binds the routine that stays, so it is not put after
/// the overload's drop, which would then be refused while the default still
/// depends on it. The plan rewrites it first, passes its rehearsal, applies,
/// verifies clean and leaves nothing to plan.
#[test]
#[ignore = "needs PostgreSQL 18 and 16 and a Docker daemon; set PBPS_TEST_PG_DB, PBPS_TEST_PG_OLD_DB and their scratch images"]
fn a_resolved_partition_default_rewritten_in_place_runs_before_its_routines_drop() {
    engines(|server, image| {
        let p = Project::new(
            server,
            image,
            "res3222-part",
            &[PARTITIONED],
            LEAVE_PARTITIONED,
        );
        let path = p.plan();
        let plan: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        let rewrite = plan["changes"]["changes"]
            .as_array()
            .unwrap()
            .iter()
            .position(|step| step["op"] == "set_partition_default" && step["table"] == "app.p1")
            .unwrap_or_else(|| panic!("no set_partition_default on app.p1 in {plan}"));
        assert!(
            rewrite < position(&plan, "drop_module", "app.f(integer)"),
            "{plan}"
        );
        p.applies(&path);
        let bound = text_of(
            p.connection(),
            "SELECT string_agg(d.refobjid::regprocedure::text, ', ') \
             FROM pg_depend d JOIN pg_attrdef a ON a.oid = d.objid \
             WHERE d.classid = 'pg_attrdef'::regclass \
             AND d.refclassid = 'pg_proc'::regclass AND a.adrelid = 'app.p1'::regclass",
        );
        assert_eq!(bound, "app.f(numeric)");
    });
}

/// The overload leaves, and the partition's own default, which called no
/// routine, is rewritten onto a call of the routine that stays.
const ONTO_PARTITIONED: &str = "ALTER TABLE app.p1 ALTER COLUMN k SET DEFAULT app.f(2::numeric); \
    DROP FUNCTION app.f(integer); \
    ALTER TABLE app.u ADD COLUMN z integer";

/// A partition's own default rewritten in place from `0` to the declared
/// `app.f(2)`, which binds the overload while it stands, is put after the
/// overload's drop as a new default is: it binds the routine that stays, and
/// the plan passes its rehearsal, applies, verifies clean and leaves nothing
/// to plan (#3222 review round 2, finding 1).
#[test]
#[ignore = "needs PostgreSQL 18 and 16 and a Docker daemon; set PBPS_TEST_PG_DB, PBPS_TEST_PG_OLD_DB and their scratch images"]
fn a_resolved_partition_default_rewritten_onto_the_overload_runs_after_its_drop() {
    let base = PARTITIONED.replace("(k DEFAULT app.f(2))", "(k DEFAULT 0)");
    assert_ne!(base, PARTITIONED);
    engines(|server, image| {
        let p = Project::new(server, image, "res3222-onto", &[&base], ONTO_PARTITIONED);
        // A pull spells the call with the cast the engine bound; a person
        // declares the call.
        let mut declared = 0;
        for file in std::fs::read_dir(p.d.dir.join("schema")).unwrap() {
            let path = file.unwrap().path();
            let pulled = std::fs::read_to_string(&path).unwrap();
            let call = pulled
                .replace("app.f((2)::numeric)", "app.f(2)")
                .replace("app.f(2::numeric)", "app.f(2)");
            if call != pulled {
                std::fs::write(path, call).unwrap();
                declared += 1;
            }
        }
        assert_eq!(declared, 1);
        let path = p.plan();
        let plan: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        let rewrite = plan["changes"]["changes"]
            .as_array()
            .unwrap()
            .iter()
            .position(|step| step["op"] == "set_partition_default" && step["table"] == "app.p1")
            .unwrap_or_else(|| panic!("no set_partition_default on app.p1 in {plan}"));
        assert!(
            position(&plan, "drop_module", "app.f(integer)") < rewrite,
            "{plan}"
        );
        p.applies(&path);
        let bound = text_of(
            p.connection(),
            "SELECT string_agg(d.refobjid::regprocedure::text, ', ') \
             FROM pg_depend d JOIN pg_attrdef a ON a.oid = d.objid \
             WHERE d.classid = 'pg_attrdef'::regclass \
             AND d.refclassid = 'pg_proc'::regclass AND a.adrelid = 'app.p1'::regclass",
        );
        assert_eq!(bound, "app.f(numeric)");
    });
}

/// Only the routine a call on an integer reaches through a cast, a stored
/// generated column calling it, and a standing expression index elsewhere,
/// which makes a plan that also adds a column one only the resolver can
/// settle.
const NUMERIC_ONLY: &str = "CREATE SCHEMA app; \
    CREATE FUNCTION app.f(numeric) RETURNS integer LANGUAGE sql IMMUTABLE \
      RETURN $1::integer; \
    CREATE TABLE app.t (id integer NOT NULL, k integer NOT NULL, \
      g integer GENERATED ALWAYS AS (app.f(id)) STORED); \
    CREATE TABLE app.u (id integer NOT NULL); \
    CREATE INDEX u_e ON app.u ((id + 7))";

/// The exact match arrives, the routine the call bound leaves, and the
/// column's unchanged call binds the exact match.
const EXACT_ARRIVES: &str = "CREATE FUNCTION app.f(integer) RETURNS integer LANGUAGE sql \
      IMMUTABLE RETURN $1 + 100; \
    ALTER TABLE app.t DROP COLUMN g; \
    DROP FUNCTION app.f(numeric); \
    ALTER TABLE app.t ADD COLUMN g integer GENERATED ALWAYS AS (app.f(id)) STORED; \
    ALTER TABLE app.u ADD COLUMN z integer";

/// Replaces the project's declarations with the files `from` holds, each
/// passed through `edit`.
fn declare(p: &Project, from: &std::path::Path, edit: impl Fn(String) -> String) {
    let schema = p.d.dir.join("schema");
    std::fs::remove_dir_all(&schema).unwrap();
    std::fs::create_dir(&schema).unwrap();
    for file in std::fs::read_dir(from).unwrap() {
        let file = file.unwrap();
        let text = edit(std::fs::read_to_string(file.path()).unwrap());
        std::fs::write(schema.join(file.file_name()), text).unwrap();
    }
}

/// A generated column declared by the plain call `app.f(id)` while only
/// `app.f(numeric)` stands keeps that text when the plan adds the exact match
/// `app.f(integer)` and drops `app.f(numeric)`. The added overload changes
/// what the unchanged text binds, so the plan is not refused: it creates the
/// exact match, rebinds the column in place, then drops the old routine,
/// passes its rehearsal, applies, verifies clean and leaves nothing to plan
/// (#3222 review round 3, finding 1). On the round's head it was refused.
#[test]
#[ignore = "needs PostgreSQL 17 or later and a Docker daemon; set PBPS_TEST_PG_DB and its scratch image"]
fn a_resolved_generated_rebinding_onto_an_added_exact_match_applies_before_the_old_routines_drop() {
    let read = |variable| std::env::var(variable).expect(variable);
    let (server, image) = (read("PBPS_TEST_PG_DB"), read("PBPS_TEST_PG_SCRATCH_IMAGE"));
    let p = Project::new(
        &server,
        &image,
        "res3222-exact",
        &[NUMERIC_ONLY],
        EXACT_ARRIVES,
    );
    let wanted = p.d.dir.join("wanted");
    std::fs::rename(p.d.dir.join("schema"), &wanted).unwrap();
    std::fs::create_dir(p.d.dir.join("schema")).unwrap();
    // A pull spells the call with the cast the engine bound; a person
    // declares the call, and that text is recorded once applied.
    let base = super::Demo::new("res3222-exact-base");
    succeeds(base.run(&["pull", "--db", p.connection()]));
    declare(&p, &base.dir.join("schema"), |pulled| {
        pulled
            .replace("app.f((id)::numeric)", "app.f(id)")
            .replace("app.f(id::numeric)", "app.f(id)")
    });
    p.d.run(&["plan"]);
    p.d.commit();
    let plain = p.d.dir.join("plain.json");
    succeeds(p.run(&["plan", "--env", "prod", "--out", plain.to_str().unwrap()]));
    p.applies_allowing(&plain, "destructive,constraint,narrowing");

    declare(&p, &wanted, |pulled| pulled);
    let path = p.plan();
    let plan: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    let rewrite = plan["changes"]["changes"]
        .as_array()
        .unwrap()
        .iter()
        .position(|step| step["op"] == "alter_column_expression" && step["column"] == "app.t.g")
        .unwrap_or_else(|| panic!("no alter_column_expression on app.t.g in {plan}"));
    let step = &plan["changes"]["changes"][rewrite];
    assert_eq!(step["from"], step["to"], "{plan}");
    assert!(
        position(&plan, "create_module", "app.f(integer)") < rewrite
            && rewrite < position(&plan, "drop_module", "app.f(numeric)"),
        "{plan}"
    );
    p.applies_allowing(&path, "destructive,constraint,narrowing");
    let bound = text_of(
        p.connection(),
        "SELECT string_agg(d.refobjid::regprocedure::text, ', ') \
         FROM pg_depend d JOIN pg_attrdef a ON a.oid = d.objid \
         WHERE d.classid = 'pg_attrdef'::regclass \
         AND d.refclassid = 'pg_proc'::regclass AND a.adrelid = 'app.t'::regclass",
    );
    assert_eq!(bound, "app.f(integer)");
}

/// The routine a call on an integer reaches through a cast, a two-argument
/// overload the one-argument call cannot reach, a stored generated column
/// calling the first, and a standing expression index elsewhere, which makes
/// a plan that also adds a column one only the resolver can settle.
const TWO_ARGUMENTS: &str = "CREATE SCHEMA app; \
    CREATE FUNCTION app.f(numeric) RETURNS integer LANGUAGE sql IMMUTABLE \
      RETURN $1::integer; \
    CREATE FUNCTION app.f(integer, integer) RETURNS integer LANGUAGE sql IMMUTABLE \
      RETURN $1 + $2 + 100; \
    CREATE TABLE app.t (id integer NOT NULL, k integer NOT NULL, \
      g integer GENERATED ALWAYS AS (app.f(id)) STORED); \
    CREATE TABLE app.u (id integer NOT NULL); \
    CREATE INDEX u_e ON app.u ((id + 7))";

/// The two-argument overload gains a default on its second argument, which
/// makes it an exact match for the one-argument call; the routine the call
/// bound leaves, and the column's unchanged call binds the rebuilt one.
const DEFAULT_ARRIVES: &str = "DROP FUNCTION app.f(integer, integer); \
    CREATE FUNCTION app.f(integer, integer DEFAULT 0) RETURNS integer LANGUAGE sql \
      IMMUTABLE RETURN $1 + $2 + 100; \
    ALTER TABLE app.t DROP COLUMN g; \
    DROP FUNCTION app.f(numeric); \
    ALTER TABLE app.t ADD COLUMN g integer GENERATED ALWAYS AS (app.f(id)) STORED; \
    ALTER TABLE app.u ADD COLUMN z integer";

/// A generated column declared by the plain call `app.f(id)`, bound to
/// `app.f(numeric)`, keeps that text when the plan gives
/// `app.f(integer, integer)` a default on its second argument and drops
/// `app.f(numeric)`. The rebuilt routine changes what the unchanged text
/// binds, so the plan is not refused: it rebuilds the routine, rebinds the
/// column in place, then drops the old routine, passes its rehearsal,
/// applies, verifies clean and leaves nothing to plan (#3222 review round 5,
/// finding 1). On the round's head it was refused.
#[test]
#[ignore = "needs PostgreSQL 17 or later and a Docker daemon; set PBPS_TEST_PG_DB and its scratch image"]
fn a_resolved_generated_rebinding_onto_a_rebuilt_overload_applies_before_the_old_routines_drop() {
    let read = |variable| std::env::var(variable).expect(variable);
    let (server, image) = (read("PBPS_TEST_PG_DB"), read("PBPS_TEST_PG_SCRATCH_IMAGE"));
    let p = Project::new(
        &server,
        &image,
        "res3222-default",
        &[TWO_ARGUMENTS],
        DEFAULT_ARRIVES,
    );
    let wanted = p.d.dir.join("wanted");
    std::fs::rename(p.d.dir.join("schema"), &wanted).unwrap();
    std::fs::create_dir(p.d.dir.join("schema")).unwrap();
    // A pull spells the call with the cast the engine bound; a person
    // declares the call, and that text is recorded once applied.
    let base = super::Demo::new("res3222-default-base");
    succeeds(base.run(&["pull", "--db", p.connection()]));
    declare(&p, &base.dir.join("schema"), |pulled| {
        pulled
            .replace("app.f((id)::numeric)", "app.f(id)")
            .replace("app.f(id::numeric)", "app.f(id)")
    });
    p.d.run(&["plan"]);
    p.d.commit();
    let plain = p.d.dir.join("plain.json");
    succeeds(p.run(&["plan", "--env", "prod", "--out", plain.to_str().unwrap()]));
    p.applies_allowing(&plain, "destructive,constraint,narrowing");

    declare(&p, &wanted, |pulled| pulled);
    let path = p.plan();
    let plan: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    let steps = plan["changes"]["changes"].as_array().unwrap();
    let rewrite = steps
        .iter()
        .position(|step| step["op"] == "alter_column_expression" && step["column"] == "app.t.g")
        .unwrap_or_else(|| panic!("no alter_column_expression on app.t.g in {plan}"));
    assert_eq!(steps[rewrite]["from"], steps[rewrite]["to"], "{plan}");
    let rebuilt = steps
        .iter()
        .rposition(|step| {
            matches!(step["op"].as_str(), Some("create_module" | "alter_module"))
                && step["id"]
                    .as_str()
                    .is_some_and(|id| id.replace(' ', "") == "app.f(integer,integer)")
        })
        .unwrap_or_else(|| panic!("no rebuild of app.f(integer, integer) in {plan}"));
    assert!(
        rebuilt < rewrite && rewrite < position(&plan, "drop_module", "app.f(numeric)"),
        "{plan}"
    );
    p.applies_allowing(&path, "destructive,constraint,narrowing");
    let bound = text_of(
        p.connection(),
        "SELECT string_agg(d.refobjid::regprocedure::text, ', ') \
         FROM pg_depend d JOIN pg_attrdef a ON a.oid = d.objid \
         WHERE d.classid = 'pg_attrdef'::regclass \
         AND d.refclassid = 'pg_proc'::regclass AND a.adrelid = 'app.t'::regclass",
    );
    assert_eq!(bound, "app.f(integer,integer)");
}
