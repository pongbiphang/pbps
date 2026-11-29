//! A parent holding a primary key and a unique constraint over the same columns
//! (#3100, DEC-3100.1). PostgreSQL 16 gives a table's key to either of the two,
//! by the order they were made, which the declarations do not hold: 18 gives it
//! to the one of its own kind. So the plan drops the table's keys over those
//! columns ahead of the attach, and the engine builds each of the parent's
//! copies of its own kind. Keys of one kind alone are left to the attach.
use super::rehearsal1671::{Project, Resolver, kept, saved, taken_off};
use super::{Pg, scalar, succeeds, text_of};
use std::collections::BTreeMap;

/// A project over `setup`, on `pg`'s server, under a name of the test's and the
/// server's own, since the two run side by side.
fn project(pg: Pg, slug: &str, setup: &str) -> Project {
    Project::new(&pg.url(), &format!("{slug}-{}", pg.major()), setup)
}

const COLUMNS: &str = "(k integer NOT NULL, n integer NOT NULL)";

/// Declares each of `partitions`, a table of the project's, a partition of
/// `app.<parent>`, each over a range of ten of its own.
fn attach(p: &Project, parent: &str, partitions: &[&str]) {
    let file = p.d.dir.join(format!("schema/app.{parent}.yml"));
    let mut tree = std::fs::read_to_string(&file).unwrap();
    tree.push_str("partitions:\n");
    for (at, table) in partitions.iter().enumerate() {
        std::fs::remove_file(p.d.dir.join(format!("schema/app.{table}.yml"))).unwrap();
        tree.push_str(&format!(
            "  {table}:\n    from: [{}]\n    to: [{}]\n",
            at * 10,
            at * 10 + 10
        ));
    }
    std::fs::write(&file, tree).unwrap();
}

/// Each key of `app.<table>`'s: its kind, and the parent's constraint it is a
/// copy of, or nothing where it is the table's own.
fn keys(p: &Project, table: &str) -> String {
    text_of(
        p.connection(),
        &format!(
            "SELECT coalesce(string_agg(c.contype::text || ' ' || coalesce(o.conname::text, ''), \
             ',' ORDER BY c.contype), '') FROM pg_constraint c \
             LEFT JOIN pg_constraint o ON o.oid = c.conparentid \
             WHERE c.conrelid = 'app.{table}'::regclass AND c.contype IN ('p', 'u')"
        ),
    )
}

/// The measured shapes on both orders of the parent's two: `app.ev`'s unique
/// constraint is made before its primary key (the order PostgreSQL 16 refuses a
/// table's key in), `app.log`'s after. Each has a table holding the primary key
/// alone, one holding the unique constraint alone, and one holding both, made in
/// the order that 16 crosses under that parent. Left to the attach on 16, one of
/// the six is refused and three get copies of the wrong kinds, which no later
/// detach can name. Planned, all six lose their keys ahead of the attach, each
/// gets a primary key and a unique constraint as the parent's copies, the plan
/// verifies and replans empty, and each detaches again.
fn releases(pg: Pg) {
    let mut setup = "CREATE SCHEMA app;".to_owned();
    for (parent, made) in [("ev", ["uq", "pk"]), ("log", ["pk", "uq"])] {
        let constraint = |table: &str, kind: &str| {
            let is = if kind == "pk" {
                "PRIMARY KEY"
            } else {
                "UNIQUE"
            };
            format!("ALTER TABLE app.{table} ADD CONSTRAINT {table}_{kind} {is} (k, n);")
        };
        setup.push_str(&format!(
            "CREATE TABLE app.{parent} {COLUMNS} PARTITION BY RANGE (k);"
        ));
        for kind in made {
            setup.push_str(&constraint(parent, kind));
        }
        // `ev_both` holds its primary key first, `log_both` its unique one.
        let crossing = if parent == "ev" {
            ["pk", "uq"]
        } else {
            ["uq", "pk"]
        };
        for (at, (shape, own)) in [
            ("key", &["pk"][..]),
            ("unique", &["uq"][..]),
            ("both", &crossing[..]),
        ]
        .into_iter()
        .enumerate()
        {
            let table = format!("{parent}_{shape}");
            setup.push_str(&format!("CREATE TABLE app.{table} {COLUMNS};"));
            for kind in own {
                setup.push_str(&constraint(&table, kind));
            }
            setup.push_str(&format!(
                "INSERT INTO app.{table} VALUES ({}, 1);",
                at * 10 + 1
            ));
        }
    }
    let p = project(pg, "mixed-keys-3100", &setup);
    let tables = ["key", "unique", "both"];
    for parent in ["ev", "log"] {
        let partitions = tables.map(|shape| format!("{parent}_{shape}"));
        attach(&p, parent, &partitions.each_ref().map(String::as_str));
    }
    let (plan, said) = p.plan("attach", &[]);
    assert_eq!(
        taken_off(&saved(&plan)),
        [
            "ev_both_pk",
            "ev_both_uq",
            "ev_key_pk",
            "ev_unique_uq",
            "log_both_pk",
            "log_both_uq",
            "log_key_pk",
            "log_unique_uq",
        ],
        "{said}"
    );
    for parent in ["ev", "log"] {
        let reason = format!("since the parent's index {parent}_pk or {parent}_uq may take it");
        assert!(said.contains(&reason), "{said}");
    }
    succeeds(p.apply(&plan, &[]));
    p.in_sync();
    for parent in ["ev", "log"] {
        for shape in tables {
            assert_eq!(
                keys(&p, &format!("{parent}_{shape}")),
                format!("p {parent}_pk,u {parent}_uq"),
                "{parent}_{shape}"
            );
        }
        let rows = format!("SELECT count(*) FROM app.{parent}");
        assert_eq!(scalar(p.connection(), &rows), 3);
    }

    // Every copy is of its own kind, so each partition detaches again.
    for parent in ["ev", "log"] {
        let file = p.d.dir.join(format!("schema/app.{parent}.yml"));
        let tree = std::fs::read_to_string(&file).unwrap();
        let (own, _) = tree.split_once("partitions:\n").unwrap();
        std::fs::write(&file, own).unwrap();
        for shape in tables {
            let table = format!("{parent}_{shape}");
            std::fs::write(
                p.d.dir.join(format!("schema/app.{table}.yml")),
                format!(
                    "table: app.{table}\ncolumns:\n  k: {{type: integer, nullable: false}}\n  \
                     \"n\": {{type: integer, nullable: false}}\n\
                     primary_key: {{name: {table}_pk, columns: [k, \"n\"]}}\n\
                     unique:\n  {table}_uq: [k, \"n\"]\n"
                ),
            )
            .unwrap();
        }
    }
    let (plan, _) = p.plan("detach", &[]);
    succeeds(p.apply(&plan, &[]));
    p.in_sync();
    for parent in ["ev", "log"] {
        for shape in tables {
            assert_eq!(keys(&p, &format!("{parent}_{shape}")), "p ,u ");
        }
    }
}

/// Negatives, keys of one kind alone over the table's columns: `app.ev` has a
/// unique constraint beside its primary key, over the same columns in another
/// order, which is another key to the engine; `app.log` has a unique constraint
/// and no primary key. Nothing is dropped, and each table's key is left to
/// become the parent's copy under its own name.
fn leaves(pg: Pg) {
    let p = project(
        pg,
        "one-kind-3100",
        &format!(
            "CREATE SCHEMA app; \
             CREATE TABLE app.ev {COLUMNS} PARTITION BY RANGE (k); \
             ALTER TABLE app.ev ADD CONSTRAINT ev_uq UNIQUE (n, k); \
             ALTER TABLE app.ev ADD CONSTRAINT ev_pk PRIMARY KEY (k, n); \
             CREATE TABLE app.late {COLUMNS}; \
             ALTER TABLE app.late ADD CONSTRAINT late_pk PRIMARY KEY (k, n); \
             CREATE TABLE app.log {COLUMNS} PARTITION BY RANGE (k); \
             ALTER TABLE app.log ADD CONSTRAINT log_uq UNIQUE (k, n); \
             CREATE TABLE app.old {COLUMNS}; \
             ALTER TABLE app.old ADD CONSTRAINT old_uq UNIQUE (k, n); \
             INSERT INTO app.late VALUES (1, 1); INSERT INTO app.old VALUES (1, 1)"
        ),
    );
    let held = ["late_pk", "old_uq"].map(|name| (name, p.oid(name)));
    attach(&p, "ev", &["late"]);
    attach(&p, "log", &["old"]);
    let (plan, said) = p.plan("attach", &[]);
    assert_eq!(taken_off(&saved(&plan)), Vec::<String>::new(), "{said}");
    succeeds(p.apply(&plan, &[]));
    p.in_sync();
    for ((name, oid), theirs) in held.iter().zip(["ev_pk", "log_uq"]) {
        assert_eq!(&p.oid(name), oid, "{name} was rebuilt");
        assert_eq!(p.parent_of(name), format!("app.{theirs}"), "{name}");
    }
}

/// With a resolver selected, the engine's own answer decides (DEC-1671.2): 18
/// keeps the table's primary key under either parent, and 16 only under the one
/// whose primary key was made first. Either plan applies and replans empty.
fn resolved(pg: Pg) {
    let image = if pg.major() == 16 {
        "PBPS_TEST_PG_OLD_SCRATCH_IMAGE"
    } else {
        "PBPS_TEST_PG_SCRATCH_IMAGE"
    };
    let image = std::env::var(image).expect(image);
    let p = project(
        pg,
        "mixed-resolved-3100",
        &format!(
            "CREATE SCHEMA app; \
             CREATE TABLE app.ev {COLUMNS} PARTITION BY RANGE (k); \
             ALTER TABLE app.ev ADD CONSTRAINT ev_uq UNIQUE (k, n); \
             ALTER TABLE app.ev ADD CONSTRAINT ev_pk PRIMARY KEY (k, n); \
             CREATE TABLE app.late {COLUMNS}; \
             ALTER TABLE app.late ADD CONSTRAINT late_pk PRIMARY KEY (k, n); \
             CREATE TABLE app.log {COLUMNS} PARTITION BY RANGE (k); \
             ALTER TABLE app.log ADD CONSTRAINT log_pk PRIMARY KEY (k, n); \
             ALTER TABLE app.log ADD CONSTRAINT log_uq UNIQUE (k, n); \
             CREATE TABLE app.old {COLUMNS}; \
             ALTER TABLE app.old ADD CONSTRAINT old_pk PRIMARY KEY (k, n); \
             INSERT INTO app.late VALUES (1, 1); INSERT INTO app.old VALUES (1, 1)"
        ),
    );
    attach(&p, "ev", &["late"]);
    attach(&p, "log", &["old"]);
    p.select(Resolver::Docker(&image));
    let (plan, said) = p.plan("kept", &[]);
    let saved = saved(&plan);
    let (keeps, drops): (&[(&str, &str)], &[&str]) = if pg.major() == 16 {
        (&[("old_pk", "log_pk")], &["late_pk"])
    } else {
        (&[("late_pk", "ev_pk"), ("old_pk", "log_pk")], &[])
    };
    let keeps: BTreeMap<String, String> = keeps
        .iter()
        .map(|(own, by)| ((*own).to_owned(), (*by).to_owned()))
        .collect();
    assert_eq!(kept(&saved), keeps, "{said}");
    assert_eq!(taken_off(&saved), drops, "{said}");
    succeeds(p.apply(&plan, &[]));
    p.in_sync();
    for (table, parent) in [("late", "ev"), ("old", "log")] {
        assert_eq!(keys(&p, table), format!("p {parent}_pk,u {parent}_uq"));
    }
}

on_both_servers! {
    an_attach_releases_a_tables_keys_under_a_parent_holding_both_kinds => releases,
    an_attach_leaves_a_tables_key_under_a_parent_holding_one_kind => leaves,
}

mod a_resolver_keeps_the_key_the_engine_gives_its_own_kind {
    #[test]
    #[ignore = "needs live PostgreSQL 16 and a Docker daemon; set PBPS_TEST_PG_OLD_DB and PBPS_TEST_PG_OLD_SCRATCH_IMAGE"]
    fn pg16() {
        super::resolved(crate::Pg::Old);
    }

    #[test]
    #[ignore = "needs live PostgreSQL 18 and a Docker daemon; set PBPS_TEST_PG_DB and PBPS_TEST_PG_SCRATCH_IMAGE"]
    fn pg18() {
        super::resolved(crate::Pg::Current);
    }
}
