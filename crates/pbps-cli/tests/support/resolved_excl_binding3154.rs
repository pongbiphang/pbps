//! An exclusion constraint's expression gets a binding verdict as an index's
//! does (#3154, DEC-3154.1): a routine that arrives or leaves rebinds it by
//! replacing the constraint, and one only the target holds, which the new
//! constraint would bind, refuses the plan.
use super::resolved_attach3075::{Project, engines};
use super::{on_server, stderr, stdout, succeeds, text_of};

/// An ordinary table, the routine its expressions call, and a standing
/// expression index elsewhere, which makes a plan that also adds a column one
/// only the resolver can settle.
pub(super) const BASE: &str = "CREATE SCHEMA app; \
    CREATE FUNCTION app.f(numeric) RETURNS integer LANGUAGE sql IMMUTABLE \
      RETURN $1::integer; \
    CREATE TABLE app.t (id integer NOT NULL, k integer NOT NULL); \
    CREATE TABLE app.u (id integer NOT NULL); \
    CREATE INDEX u_e ON app.u ((id + 7))";

pub(super) const COLUMN: &str = "ALTER TABLE app.u ADD COLUMN z integer";

pub(super) const KEY: &str = "ALTER TABLE app.t ADD CONSTRAINT t_a EXCLUDE USING btree \
    (k WITH =, (app.f(id)) WITH =)";

const PREDICATE: &str = "ALTER TABLE app.t ADD CONSTRAINT t_a EXCLUDE USING btree \
    (k WITH =) WHERE (app.f(id) > 0)";

pub(super) const INDEX: &str = "CREATE INDEX t_e ON app.t ((app.f(id)))";

/// The overload `app.f(id)` binds in place of `app.f(numeric)` once it exists.
pub(super) const OVERLOAD: &str = "CREATE FUNCTION app.f(integer) RETURNS integer LANGUAGE sql \
    IMMUTABLE RETURN $1 + 100";

/// [`OVERLOAD`] as a declaration, in the spelling a pull writes.
pub(super) const OVERLOAD_FILE: &str = "schema/app.f%28integer%29.function.yml";
pub(super) const OVERLOAD_DECLARATION: &str = "function: app.f(integer)\npublic_execute: true\n\n\
    definition: |-\n  (integer)\n   RETURNS integer\n   LANGUAGE sql\n   IMMUTABLE\n  \
    RETURN ($1 + 100)\n";

/// A project whose declarations add `objects` to the table. A pull spells each
/// call with the cast the engine bound, which would pin it to one overload; a
/// person declares the call.
fn declaring(server: &str, image: &str, slug: &str, objects: &str) -> Project {
    declared(
        server,
        image,
        slug,
        &[BASE],
        &format!("{objects}; {COLUMN}"),
    )
}

/// A project whose declarations are what `before` becomes once `change` has
/// run, with the calls spelled as a person declares them.
pub(super) fn declared(
    server: &str,
    image: &str,
    slug: &str,
    before: &[&str],
    change: &str,
) -> Project {
    let p = Project::new(server, image, slug, before, change);
    let mut respelled = false;
    for file in std::fs::read_dir(p.d.dir.join("schema")).unwrap() {
        let path = file.unwrap().path();
        let pulled = std::fs::read_to_string(&path).unwrap();
        let declared = pulled
            .replace("app.f(id::numeric)", "app.f(id)")
            .replace("app.f((id)::numeric)", "app.f(id)")
            .replace("app.f((1)::numeric)", "app.f(1)");
        if declared != pulled {
            std::fs::write(&path, declared).unwrap();
            respelled = true;
        }
    }
    assert!(respelled, "no declaration held a call to respell");
    p
}

/// The routine the engine recorded that the index of this name calls.
pub(super) fn binds(p: &Project, index: &str) -> String {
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
/// place of the routine they bound, then takes it away again. Each plan applies,
/// leaves the database as declared, and each object is bound as a fresh creation
/// of the declarations would bind it.
#[test]
#[ignore = "needs PostgreSQL 18 and 16 and a Docker daemon; set PBPS_TEST_PG_DB, PBPS_TEST_PG_OLD_DB and their scratch images"]
fn a_resolved_exclusion_is_rebound_as_an_index_is_when_its_routine_changes() {
    let deferrable = format!("{KEY} DEFERRABLE INITIALLY DEFERRED; {INDEX}");
    let indexes = format!("{INDEX}; CREATE INDEX t_f ON app.t (k, (app.f(id)))");
    engines(|server, image| {
        for (slug, objects, names) in [
            ("res3154-key", KEY, &["t_a"][..]),
            ("res3154-where", PREDICATE, &["t_a"][..]),
            // Beside the index the same routine decides, and two indexes
            // alike: every one is gone before the routine, and back after it.
            ("res3154-both", deferrable.as_str(), &["t_a", "t_e"][..]),
            ("res3154-two", indexes.as_str(), &["t_e", "t_f"][..]),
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

/// A column renamed under an exclusion's key while its definition changes: the
/// plan drops the constraint once, whether or not a routine arrives with it.
#[test]
#[ignore = "needs PostgreSQL 18 and 16 and a Docker daemon; set PBPS_TEST_PG_DB, PBPS_TEST_PG_OLD_DB and their scratch images"]
fn a_resolved_exclusion_over_a_renamed_column_is_replaced_once() {
    engines(|server, image| {
        for (slug, arrives) in [("res3154-col", true), ("res3154-col-alone", false)] {
            let p = declaring(server, image, slug, KEY);
            p.applies(&p.plan());
            let path = p.d.dir.join("schema/app.t.yml");
            let declared = std::fs::read_to_string(&path).unwrap();
            let mut renamed = declared
                .replace("\n  k:\n", "\n  k2:\n")
                .replace("column: k\n", "column: k2\n");
            assert_eq!(renamed.matches("k2").count(), 2, "{declared}");
            let last = "operator: =\n";
            let at = renamed.rfind(last).expect("the exclusion's keys") + last.len();
            renamed.insert_str(at, "    where: id > 0\n");
            std::fs::write(path, renamed).unwrap();
            // Another added column keeps the plan one the resolver settles,
            // with a routine or without.
            let other = p.d.dir.join("schema/app.u.yml");
            let declared = std::fs::read_to_string(&other).unwrap();
            let more = declared.replace(
                "  z:\n    type: integer\n",
                "  z:\n    type: integer\n  y:\n    type: integer\n",
            );
            assert_ne!(more, declared, "{declared}");
            std::fs::write(other, more).unwrap();
            if arrives {
                std::fs::write(p.d.dir.join(OVERLOAD_FILE), OVERLOAD_DECLARATION).unwrap();
            }
            succeeds(p.d.run(&["rename", "app.t.k", "k2"]));
            let plan = p.plan();
            assert_eq!(replaces(&plan, "t_a"), (1, 1), "{slug}");
            p.applies_allowing(&plan, "destructive,constraint,rename");
            let routine = if arrives {
                "app.f(integer)"
            } else {
                "app.f(numeric)"
            };
            assert_eq!(binds(&p, "t_a"), routine, "{slug}");
            let defined = text_of(
                p.connection(),
                "SELECT pg_get_constraintdef(oid) FROM pg_constraint \
                 WHERE conrelid = 'app.t'::regclass AND conname = 't_a'",
            );
            assert!(defined.contains("(k2 WITH ="), "{slug}: {defined}");
            assert!(defined.contains("id > 0"), "{slug}: {defined}");
        }
    });
}

/// A parent's definition replaced by one a partition's own index or exclusion
/// already is: the plan's rehearsal records that the engine takes it, and the
/// rebinding states the addition once, with that record.
#[test]
#[ignore = "needs PostgreSQL 18 and 16 and a Docker daemon; set PBPS_TEST_PG_DB, PBPS_TEST_PG_OLD_DB and their scratch images"]
fn a_resolved_parent_replacement_that_takes_a_partitions_own_adds_it_once() {
    const TREE: &str = "CREATE TABLE app.p (id integer NOT NULL, k integer NOT NULL) \
        PARTITION BY LIST (k); \
        CREATE TABLE app.p1 PARTITION OF app.p FOR VALUES IN (1)";
    let takes = |p: &Project, own: &str| {
        let plan = p.plan();
        assert_eq!(replaces(&plan, "p_a"), (1, 1), "{own}");
        p.applies(&plan);
        assert_eq!(p.parent_of(own), "app.p_a", "{own}");
    };
    engines(|server, image| {
        let before = "CREATE INDEX p_a ON app.p (k, (app.f(id))); \
            CREATE INDEX p1_own ON app.p1 (k, (app.f(id))) WHERE id > 0";
        let change = "DROP INDEX app.p_a; \
            CREATE INDEX p_a ON app.p (k, (app.f(id))) WHERE id > 0";
        let p = Project::new(server, image, "res3154-take", &[BASE, TREE, before], change);
        takes(&p, "p1_own");
    });
    // PostgreSQL 16 takes no exclusion on a partitioned table.
    let read = |variable| std::env::var(variable).expect(variable);
    let (server, image) = (read("PBPS_TEST_PG_DB"), read("PBPS_TEST_PG_SCRATCH_IMAGE"));
    let excludes = |on: &str, name: &str, filter: &str| {
        format!(
            "ALTER TABLE app.{on} ADD CONSTRAINT {name} EXCLUDE USING btree \
             (k WITH =, (app.f(id)) WITH =){filter}"
        )
    };
    let before = format!(
        "{}; {}",
        excludes("p", "p_a", ""),
        excludes("p1", "p1_own", " WHERE (id > 0)")
    );
    let change = format!(
        "ALTER TABLE app.p DROP CONSTRAINT p_a; {}",
        excludes("p", "p_a", " WHERE (id > 0)")
    );
    let p = Project::new(
        &server,
        &image,
        "res3154-take-excl",
        &[BASE, TREE, &before],
        &change,
    );
    // The partition's own leaves the declarations, which a person records.
    succeeds(p.d.run(&[
        "drop-exclusion",
        "app.p1",
        "p1_own",
        "--reason",
        "the parent's takes it",
    ]));
    takes(&p, "p1_own");
}

/// A routine leaves a partitioned table's default and its partition's own. The
/// new expressions go in after the drop where the plan can put them there, and
/// a plan that states the partition's default twice, because its text changes
/// too, keeps an order the engine takes.
#[test]
#[ignore = "needs PostgreSQL 18 and 16 and a Docker daemon; set PBPS_TEST_PG_DB, PBPS_TEST_PG_OLD_DB and their scratch images"]
fn a_resolved_routine_drop_applies_under_a_partitioned_tables_defaults() {
    const TREE: &str = "CREATE TABLE app.p (id integer NOT NULL, \
          k integer NOT NULL DEFAULT app.f(1)) PARTITION BY LIST (id); \
        CREATE TABLE app.p1 PARTITION OF app.p (k DEFAULT app.f(2)) FOR VALUES IN (1)";
    const CHANGE: &str = "ALTER TABLE app.p ALTER COLUMN k DROP DEFAULT; \
        DROP FUNCTION app.f(integer); \
        ALTER TABLE app.p ALTER COLUMN k SET DEFAULT app.f(1); \
        ALTER TABLE app.p1 ALTER COLUMN k SET DEFAULT app.f(2)";
    engines(|server, image| {
        for (slug, respelled) in [("res3154-leave", false), ("res3154-leave-text", true)] {
            let p = Project::new(server, image, slug, &[BASE, OVERLOAD, TREE], CHANGE);
            // The pull writes each call with the cast the engine bound. A
            // person who keeps the call as it was leaves the text unchanged.
            if !respelled {
                let path = p.d.dir.join("schema/app.p.yml");
                let pulled = std::fs::read_to_string(&path).unwrap();
                let declared = pulled
                    .replace("app.f((1)::numeric)", "app.f(1)")
                    .replace("app.f((2)::numeric)", "app.f(2)");
                assert_ne!(declared, pulled, "{pulled}");
                std::fs::write(path, declared).unwrap();
            }
            p.applies(&p.plan());
            let bound = text_of(
                p.connection(),
                "SELECT string_agg(DISTINCT d.refobjid::regprocedure::text, ', ') \
                 FROM pg_depend d JOIN pg_attrdef a ON a.oid = d.objid \
                 WHERE d.classid = 'pg_attrdef'::regclass \
                 AND d.refclassid = 'pg_proc'::regclass \
                 AND a.adrelid IN ('app.p'::regclass, 'app.p1'::regclass)",
            );
            assert_eq!(bound, "app.f(numeric)", "{slug}");
        }
    });
}

/// Two tables of one shape beside [`BASE`]'s.
const PAIR: &str = "CREATE TABLE app.a (id integer NOT NULL, k integer NOT NULL); \
    CREATE TABLE app.b (id integer NOT NULL, k integer NOT NULL)";

/// A project over [`PAIR`] whose `owner` holds `object`, deployed by pbps so
/// that the call is recorded as a person declares it.
fn deployed(server: &str, image: &str, slug: &str, object: &str) -> Project {
    let change = format!("{object}; {COLUMN}");
    let p = Project::new(server, image, slug, &[BASE, PAIR], &change);
    for table in ["a", "b"] {
        let path = p.d.dir.join(format!("schema/app.{table}.yml"));
        let pulled = std::fs::read_to_string(&path).unwrap();
        std::fs::write(
            path,
            pulled
                .replace("app.f(id::numeric)", "app.f(id)")
                .replace("app.f((id)::numeric)", "app.f(id)"),
        )
        .unwrap();
    }
    p.applies(&p.plan());
    p
}

/// One table's declaration written under another's name.
fn declared_as(p: &Project, table: &str, name: &str) -> String {
    let path = p.d.dir.join(format!("schema/app.{table}.yml"));
    let declared = std::fs::read_to_string(path).unwrap();
    let renamed = declared.replace(
        &format!("table: app.{table}\n"),
        &format!("table: app.{name}\n"),
    );
    assert_ne!(renamed, declared);
    renamed
}

/// A name freed and taken in one plan, its object's along with it, while an
/// overload arrives. The old object was another table's, so nothing is torn
/// down where the new one goes: it is only added (DEC-3154.1). A name is freed
/// in one revision and taken in the next, as identity intents require.
#[test]
#[ignore = "needs PostgreSQL 18 and 16 and a Docker daemon; set PBPS_TEST_PG_DB, PBPS_TEST_PG_OLD_DB and their scratch images"]
fn a_resolved_name_taken_by_another_table_is_added_there_and_not_torn_down() {
    let on = |table: &str, object: &str| {
        object
            .replace("app.t", &format!("app.{table}"))
            .replace("t_a", "x")
            .replace("t_e", "x")
    };
    engines(|server, image| {
        // `app.a` is dropped with its object and `app.b` takes its name.
        for (slug, object) in [("res3154-taken", KEY), ("res3154-taken-index", INDEX)] {
            let p = deployed(server, image, slug, &on("a", object));
            let schema = p.d.dir.join("schema");
            let with_object = std::fs::read_to_string(schema.join("app.a.yml")).unwrap();
            std::fs::remove_file(schema.join("app.a.yml")).unwrap();
            succeeds(p.d.run(&["drop-table", "app.a", "--reason", "replaced"]));
            succeeds(p.d.run(&["plan"]));
            p.d.commit();
            std::fs::write(schema.join("app.a.yml"), with_object).unwrap();
            std::fs::remove_file(schema.join("app.b.yml")).unwrap();
            succeeds(p.d.run(&["rename-table", "app.b", "app.a"]));
            std::fs::write(p.d.dir.join(OVERLOAD_FILE), OVERLOAD_DECLARATION).unwrap();
            let plan = p.plan();
            assert_eq!(replaces(&plan, "x"), (0, 1), "{slug}");
            p.applies_allowing(&plan, "destructive,constraint,rename");
            assert_eq!(binds(&p, "x"), "app.f(integer)", "{slug}");
        }
        // Both tables stay: `app.a` is renamed away and `app.b` takes its
        // name, and the object moves from the one to the other. The plan's own
        // drop and add are the only ones.
        let slug = "res3154-moved";
        let p = deployed(server, image, slug, &on("b", KEY));
        let schema = p.d.dir.join("schema");
        let with_object = declared_as(&p, "b", "a");
        let (without, object) = with_object
            .split_once("\nexclude:\n")
            .expect("the exclusion");
        let (bare, other) = (format!("{without}\n"), declared_as(&p, "a", "old"));
        let held = format!("{}\nexclude:\n{object}", other.trim_end());
        std::fs::remove_file(schema.join("app.a.yml")).unwrap();
        std::fs::write(schema.join("app.old.yml"), other).unwrap();
        succeeds(p.d.run(&["rename-table", "app.a", "app.old"]));
        succeeds(p.d.run(&["plan"]));
        p.d.commit();
        std::fs::remove_file(schema.join("app.b.yml")).unwrap();
        std::fs::write(schema.join("app.a.yml"), bare).unwrap();
        std::fs::write(schema.join("app.old.yml"), held).unwrap();
        succeeds(p.d.run(&["rename-table", "app.b", "app.a"]));
        succeeds(p.d.run(&["drop-exclusion", "app.a", "x", "--reason", "moved"]));
        std::fs::write(p.d.dir.join(OVERLOAD_FILE), OVERLOAD_DECLARATION).unwrap();
        let plan = p.plan();
        assert_eq!(replaces(&plan, "x"), (1, 1), "{slug}");
        p.applies_allowing(&plan, "destructive,constraint,rename");
        assert_eq!(binds(&p, "x"), "app.f(integer)", "{slug}");
    });
}

/// The schemas whose tables hand a name on below.
const HOMES: &str = "CREATE SCHEMA app; CREATE SCHEMA a; CREATE SCHEMA b; CREATE SCHEMA c; \
    CREATE TABLE app.ref (id integer)";

const OLD_ROUTINE: &str = "CREATE FUNCTION app.f(numeric) RETURNS integer LANGUAGE sql \
    IMMUTABLE RETURN $1::integer";

const OLD_ROUTINE_FILE: &str = "schema/app.f%28numeric%29.function.yml";

/// `a.t` and `b.t`, each with an `x`; `b.t`'s binds no routine.
const TWO_HOMES: &str = "CREATE TABLE a.t (id integer NOT NULL, k integer NOT NULL); \
    CREATE TABLE b.t (id integer NOT NULL, k integer NOT NULL); \
    ALTER TABLE b.t ADD CONSTRAINT x EXCLUDE USING btree (k WITH =)";

/// A pull's calls respelled as a person declares them.
fn undeclare_casts(p: &Project, files: &[&str]) {
    for file in files {
        let path = p.d.dir.join(file);
        let pulled = std::fs::read_to_string(&path).unwrap();
        std::fs::write(
            path,
            pulled
                .replace("app.f(id::numeric)", "app.f(id)")
                .replace("app.f((id)::numeric)", "app.f(id)"),
        )
        .unwrap();
    }
}

/// Deploys the declarations, resolved or not: new objects can raise no question.
fn deploys(p: &Project) {
    succeeds(p.d.run(&["plan"]));
    p.d.commit();
    let path = p.d.dir.join("plan.json");
    succeeds(p.run(&["plan", "--env", "prod", "--out", path.to_str().unwrap()]));
    p.applies(&path);
}

/// A project over `objects`, deployed by pbps so each call is recorded as a
/// person declares it, whose old routine the target holds and the project does
/// not: the objects calling it are then all there is to resolve.
fn beside_an_external(
    server: &str,
    image: &str,
    slug: &str,
    objects: &str,
    files: &[&str],
) -> Project {
    let change = format!("{OLD_ROUTINE}; {objects}");
    let p = Project::new(server, image, slug, &[HOMES], &change);
    std::fs::remove_file(p.d.dir.join(OLD_ROUTINE_FILE)).unwrap();
    on_server(p.connection(), OLD_ROUTINE);
    undeclare_casts(&p, files);
    let config = p.d.dir.join("pbps.yml");
    let resolved = std::fs::read_to_string(&config).unwrap();
    let ordinary = resolved.replace("    resolve_with: scratch\n", "");
    assert_ne!(ordinary, resolved);
    std::fs::write(&config, ordinary).unwrap();
    deploys(&p);
    let external = resolved.replace(
        "    pull: never\n",
        "    pull: never\n    externals: externals.sql\n",
    );
    assert_ne!(external, resolved);
    std::fs::write(&config, external).unwrap();
    std::fs::write(p.d.dir.join("externals.sql"), format!("{OLD_ROUTINE};\n")).unwrap();
    p
}

/// A declared table moved from one name to another, with its rename recorded.
fn handed_on(p: &Project, from: &str, to: &str, declared: &str) {
    let schema = p.d.dir.join("schema");
    let renamed = declared.replace(&format!("table: {from}\n"), &format!("table: {to}\n"));
    assert_ne!(renamed, declared);
    std::fs::remove_file(schema.join(format!("{from}.yml"))).unwrap();
    std::fs::write(schema.join(format!("{to}.yml")), renamed).unwrap();
    succeeds(p.d.run(&["rename-table", from, to]));
}

/// `a.t` moves to `c.t`, and in a second revision `b.t` takes the name `a.t`
/// and drops its own exclusion, while the overload arrives. Identity intents
/// hand one name on in each revision.
fn moves_two_names(p: &Project) {
    let schema = p.d.dir.join("schema");
    let read = |table: &str| std::fs::read_to_string(schema.join(format!("{table}.yml"))).unwrap();
    handed_on(p, "a.t", "c.t", &read("a.t"));
    succeeds(p.d.run(&["plan"]));
    p.d.commit();
    let declared = read("b.t");
    let (bare, _) = declared.split_once("\nexclude:\n").expect("the exclusion");
    handed_on(p, "b.t", "a.t", &format!("{bare}\n"));
    succeeds(p.d.run(&["drop-exclusion", "a.t", "x", "--reason", "retired"]));
    std::fs::write(p.d.dir.join(OVERLOAD_FILE), OVERLOAD_DECLARATION).unwrap();
}

/// The routine the engine recorded that this index or check calls.
fn calls(p: &Project, catalog: &str, object: &str) -> String {
    text_of(
        p.connection(),
        &format!(
            "SELECT coalesce(string_agg(refobjid::regprocedure::text, ', '), '') \
             FROM pg_depend WHERE classid = '{catalog}'::regclass AND objid = {object} \
             AND refclassid = 'pg_proc'::regclass"
        ),
    )
}

/// The other table's dropped exclusion is spelled as the surviving index is.
/// That drop shows nothing recreated: the index is still the resolver's to
/// answer, and is rebound (DEC-3154.1).
#[test]
#[ignore = "needs PostgreSQL 18 and 16 and a Docker daemon; set PBPS_TEST_PG_DB, PBPS_TEST_PG_OLD_DB and their scratch images"]
fn a_resolved_index_is_rebound_though_another_tables_drop_is_spelled_like_it() {
    engines(|server, image| {
        let objects = format!("{TWO_HOMES}; CREATE INDEX x ON a.t ((app.f(id)))");
        let p = beside_an_external(
            server,
            image,
            "res3154-spelled",
            &objects,
            &["schema/a.t.yml"],
        );
        let index = |at: &str| calls(&p, "pg_class", &format!("'{at}.x'::regclass"));
        assert_eq!(index("a"), "app.f(numeric)");
        moves_two_names(&p);
        let plan = p.plan();
        p.applies_allowing(&plan, "destructive,constraint,rename");
        assert_eq!(index("c"), "app.f(integer)");
    });
}

/// Two tables' exclusions are dropped under one spelling, the moving table's
/// before the renames and the other's after them. Both drops are stated
/// (DEC-3154.1).
#[test]
#[ignore = "needs PostgreSQL 18 and 16 and a Docker daemon; set PBPS_TEST_PG_DB, PBPS_TEST_PG_OLD_DB and their scratch images"]
fn a_resolved_rebinding_drops_both_tables_exclusions_spelled_alike() {
    engines(|server, image| {
        let change = format!(
            "{TWO_HOMES}; ALTER TABLE a.t ADD CONSTRAINT x EXCLUDE USING btree \
             (k WITH =, (app.f(id)) WITH =)"
        );
        let p = Project::new(
            server,
            image,
            "res3154-alike",
            &[HOMES, OLD_ROUTINE],
            &change,
        );
        undeclare_casts(&p, &["schema/a.t.yml"]);
        deploys(&p);
        let index = |at: &str| calls(&p, "pg_class", &format!("'{at}.x'::regclass"));
        assert_eq!(index("a"), "app.f(numeric)");
        moves_two_names(&p);
        let plan = p.plan();
        assert_eq!(replaces(&plan, "x"), (2, 1));
        p.applies_allowing(&plan, "destructive,constraint,rename");
        assert_eq!(index("c"), "app.f(integer)");
    });
}

/// A table is dropped and the other takes its name, each with a check `x`. The
/// dropped one's is not the survivor's answer, which the resolver still gives
/// (DEC-3154.1).
#[test]
#[ignore = "needs PostgreSQL 18 and 16 and a Docker daemon; set PBPS_TEST_PG_DB, PBPS_TEST_PG_OLD_DB and their scratch images"]
fn a_resolved_check_is_rebound_when_it_takes_a_dropped_tables_name() {
    engines(|server, image| {
        let objects = "CREATE TABLE a.t (id integer NOT NULL, \
              CONSTRAINT x CHECK (app.f(id) > 0)); \
            CREATE TABLE a.u (id integer NOT NULL, CONSTRAINT x CHECK (id > 0))";
        let p = beside_an_external(server, image, "res3154-heir", objects, &["schema/a.t.yml"]);
        let check = |table: &str| {
            let object = format!(
                "(SELECT oid FROM pg_constraint WHERE conrelid = 'a.{table}'::regclass \
                 AND conname = 'x')"
            );
            calls(&p, "pg_constraint", &object)
        };
        assert_eq!(check("t"), "app.f(numeric)");
        let schema = p.d.dir.join("schema");
        let declared = std::fs::read_to_string(schema.join("a.t.yml")).unwrap();
        std::fs::remove_file(schema.join("a.u.yml")).unwrap();
        succeeds(p.d.run(&["drop-table", "a.u", "--reason", "replaced"]));
        succeeds(p.d.run(&["plan"]));
        p.d.commit();
        handed_on(&p, "a.t", "a.u", &declared);
        std::fs::write(p.d.dir.join(OVERLOAD_FILE), OVERLOAD_DECLARATION).unwrap();
        let plan = p.plan();
        p.applies_allowing(&plan, "destructive,constraint,rename");
        assert_eq!(check("u"), "app.f(integer)");
    });
}

/// A parent with the partition a test detaches or drops and one that stays.
const LEAVING: &str = "CREATE TABLE app.p (id integer NOT NULL, k integer NOT NULL) \
    PARTITION BY LIST (k); \
    CREATE TABLE app.p1 PARTITION OF app.p FOR VALUES IN (1); \
    CREATE TABLE app.p2 PARTITION OF app.p FOR VALUES IN (2)";

/// The detach, as the database that the detached declaration is pulled from
/// runs it.
const DETACH: &str = "ALTER TABLE app.p DETACH PARTITION app.p1";

/// What a parent holds while its partitions move.
struct Held {
    slug: &'static str,
    object: &'static str,
    /// The catalog holding what the object binds.
    class: &'static str,
    /// The object's row there, on the table given.
    row: fn(&str) -> String,
}

const HELD_INDEX: Held = Held {
    slug: "index",
    object: "CREATE INDEX p_e ON app.p ((app.f(id)))",
    class: "pg_class",
    row: |table| {
        format!("(SELECT indexrelid FROM pg_index WHERE indrelid = 'app.{table}'::regclass)")
    },
};

const HELD_CHECK: Held = Held {
    slug: "check",
    object: "ALTER TABLE app.p ADD CONSTRAINT p_c CHECK (app.f(id) > -1000)",
    class: "pg_constraint",
    row: |table| {
        format!(
            "(SELECT oid FROM pg_constraint WHERE conrelid = 'app.{table}'::regclass \
             AND conname = 'p_c')"
        )
    },
};

const HELD_EXCLUSION: Held = Held {
    slug: "excl",
    object: "ALTER TABLE app.p ADD CONSTRAINT p_x EXCLUDE USING btree \
        (k WITH =, (app.f(id)) WITH =)",
    class: "pg_class",
    row: HELD_INDEX.row,
};

/// Declares one table as `from` has it. A person declares the call, not the
/// cast a pull writes.
fn declare_call(p: &Project, from: &std::path::Path, table: &str) {
    let pulled = std::fs::read_to_string(from.join(format!("app.{table}.yml"))).unwrap();
    let declared = pulled
        .replace("app.f(id::numeric)", "app.f(id)")
        .replace("app.f((id)::numeric)", "app.f(id)");
    assert_ne!(declared, pulled, "{pulled}");
    std::fs::write(p.d.dir.join(format!("schema/app.{table}.yml")), declared).unwrap();
}

/// The declarations pulled from a database that ran `statements`.
fn shape(server: &str, slug: &str, statements: &[&str]) -> super::Demo {
    let own = super::OwnDatabase::new(server, slug);
    for statement in statements {
        on_server(own.connection(), statement);
    }
    let pulled = super::Demo::new(slug);
    succeeds(pulled.run(&["pull", "--db", own.connection()]));
    pulled
}

/// A project over `tree` whose `app.p` holds `held`, deployed by pbps so that
/// the call is recorded as a person declares it.
fn parent_holding(server: &str, image: &str, slug: &str, tree: &str, held: &Held) -> Project {
    let change = format!("{}; {COLUMN}", held.object);
    let p = Project::new(server, image, slug, &[BASE, tree], &change);
    declare_call(&p, &p.d.dir.join("schema"), "p");
    p.applies(&p.plan());
    p
}

/// A parent's rebinding in the plan that detaches a partition is refused: the
/// parent's replacement would not reach the detached table, whose copy keeps the
/// old routine, and apply would fail on it. In two plans, the detach first, the
/// same declarations apply and all three tables bind the new routine
/// (DEC-3154.1).
fn a_parents_rebinding_waits_for_the_detach(server: &str, image: &str, major: u8, held: &Held) {
    let slug = format!("res3154-leaves-{}{major}", held.slug);
    let p = parent_holding(server, image, &slug, LEAVING, held);
    let bound = |table: &str| calls(&p, held.class, &(held.row)(table));
    for table in ["p", "p1", "p2"] {
        assert_eq!(bound(table), "app.f(numeric)", "{slug} {table}");
    }

    // The detached table holds its copy as its own, under the name it has.
    let statements = [BASE, LEAVING, held.object, DETACH];
    let apart = shape(server, &format!("{slug}-apart"), &statements);
    // The parent's file lists its partitions, so both are the detached shape's.
    for table in ["p", "p1"] {
        declare_call(&p, &apart.dir.join("schema"), table);
    }

    let overload = p.d.dir.join(OVERLOAD_FILE);
    std::fs::write(&overload, OVERLOAD_DECLARATION).unwrap();
    p.d.run(&["plan"]);
    p.d.commit();
    let path = p.d.dir.join("refused.json");
    let refused = p.run(&["plan", "--env", "prod", "--out", path.to_str().unwrap()]);
    let said = stderr(&refused);
    assert!(
        !refused.status.success()
            && !path.exists()
            && said.contains(
                "to rebind it while this plan detaches app.p1; make the detach and the \
                 rebinding in separate plans"
            ),
        "{slug}: {}{said}",
        stdout(&refused)
    );

    // The detach alone: nothing binds differently, and the plan is ordinary.
    std::fs::remove_file(&overload).unwrap();
    p.d.run(&["plan"]);
    p.d.commit();
    let path = p.d.dir.join("detach.json");
    succeeds(p.run(&["plan", "--env", "prod", "--out", path.to_str().unwrap()]));
    p.applies(&path);

    std::fs::write(&overload, OVERLOAD_DECLARATION).unwrap();
    p.applies(&p.plan());
    for table in ["p", "p1", "p2"] {
        assert_eq!(bound(table), "app.f(integer)", "{slug} {table}");
    }
}

#[test]
#[ignore = "needs PostgreSQL 18 and a Docker daemon; set PBPS_TEST_PG_DB and its scratch image"]
fn a_resolved_rebinding_beside_a_detach_is_refused_on_postgres_18() {
    let read = |variable| std::env::var(variable).expect(variable);
    let (server, image) = (read("PBPS_TEST_PG_DB"), read("PBPS_TEST_PG_SCRATCH_IMAGE"));
    for held in [HELD_EXCLUSION, HELD_INDEX, HELD_CHECK] {
        a_parents_rebinding_waits_for_the_detach(&server, &image, 18, &held);
    }
}

#[test]
#[ignore = "needs PostgreSQL 16 and a Docker daemon; set PBPS_TEST_PG_OLD_DB and its scratch image"]
fn a_resolved_rebinding_beside_a_detach_is_refused_on_postgres_16() {
    let read = |variable| std::env::var(variable).expect(variable);
    let (server, image) = (
        read("PBPS_TEST_PG_OLD_DB"),
        read("PBPS_TEST_PG_OLD_SCRATCH_IMAGE"),
    );
    // PostgreSQL 16 takes no exclusion on a partitioned table.
    for held in [HELD_INDEX, HELD_CHECK] {
        a_parents_rebinding_waits_for_the_detach(&server, &image, 16, &held);
    }
}

/// The parent's tree before `app.p1` joins it: a table of its own shape.
const JOINING: &str = "CREATE TABLE app.p (id integer NOT NULL, k integer NOT NULL) \
    PARTITION BY LIST (k); \
    CREATE TABLE app.p1 (id integer NOT NULL, k integer NOT NULL); \
    CREATE TABLE app.p2 PARTITION OF app.p FOR VALUES IN (2)";

/// A partition attached or dropped in the plan that rebinds its parent leaves
/// no copy with the old routine: the plan applies, and every table the parent
/// then has binds the new one (DEC-3154.1).
fn a_parents_rebinding_applies_beside_an_attach_and_a_drop(
    server: &str,
    image: &str,
    major: u8,
    held: &Held,
) {
    for attach in [true, false] {
        let how = if attach { "joins" } else { "goes" };
        let slug = format!("res3154-{how}-{}{major}", held.slug);
        let tree = if attach { JOINING } else { LEAVING };
        let p = parent_holding(server, image, &slug, tree, held);
        let mut statements = vec![BASE, LEAVING, held.object];
        if !attach {
            statements.push("DROP TABLE app.p1");
        }
        let after = shape(server, &format!("{slug}-after"), &statements);
        declare_call(&p, &after.dir.join("schema"), "p");
        if attach {
            std::fs::remove_file(p.d.dir.join("schema/app.p1.yml")).unwrap();
        } else {
            succeeds(p.d.run(&["drop-table", "app.p1", "--reason", "gone"]));
        }
        std::fs::write(p.d.dir.join(OVERLOAD_FILE), OVERLOAD_DECLARATION).unwrap();
        p.applies(&p.plan());
        let tables: &[&str] = if attach {
            &["p", "p1", "p2"]
        } else {
            &["p", "p2"]
        };
        for table in tables {
            assert_eq!(
                calls(&p, held.class, &(held.row)(table)),
                "app.f(integer)",
                "{slug} {table}"
            );
        }
        let partitions = text_of(
            p.connection(),
            "SELECT string_agg(inhrelid::regclass::text, ', ' ORDER BY inhrelid::regclass::text) \
             FROM pg_inherits WHERE inhparent = 'app.p'::regclass",
        );
        let expected = if attach { "app.p1, app.p2" } else { "app.p2" };
        assert_eq!(partitions, expected, "{slug}");
    }
}

#[test]
#[ignore = "needs PostgreSQL 18 and a Docker daemon; set PBPS_TEST_PG_DB and its scratch image"]
fn a_resolved_rebinding_beside_an_attach_or_a_drop_applies_on_postgres_18() {
    let read = |variable| std::env::var(variable).expect(variable);
    let (server, image) = (read("PBPS_TEST_PG_DB"), read("PBPS_TEST_PG_SCRATCH_IMAGE"));
    for held in [HELD_EXCLUSION, HELD_INDEX] {
        a_parents_rebinding_applies_beside_an_attach_and_a_drop(&server, &image, 18, &held);
    }
}

#[test]
#[ignore = "needs PostgreSQL 16 and a Docker daemon; set PBPS_TEST_PG_OLD_DB and its scratch image"]
fn a_resolved_rebinding_beside_an_attach_or_a_drop_applies_on_postgres_16() {
    let read = |variable| std::env::var(variable).expect(variable);
    let (server, image) = (
        read("PBPS_TEST_PG_OLD_DB"),
        read("PBPS_TEST_PG_OLD_SCRATCH_IMAGE"),
    );
    // PostgreSQL 16 takes no exclusion on a partitioned table.
    a_parents_rebinding_applies_beside_an_attach_and_a_drop(&server, &image, 16, &HELD_INDEX);
}
