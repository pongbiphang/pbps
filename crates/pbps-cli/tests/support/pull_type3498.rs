//! A type `validate` refuses is left out of a `pull` and named, with what cannot stand without
//! it, instead of stopping the whole pull (#3498 box 4, DEC-3498.1): the pull writes the rest,
//! and the project it writes passes `validate`, pulls again with no difference and plans empty.

use super::{Demo, OwnDatabase, code, on_server, server, stderr, stdout, succeeds};
use std::collections::BTreeSet;
use std::process::Output;

fn said(output: &Output) -> String {
    format!("{}{}", stdout(output), stderr(output))
}

/// Ten types `validate` accepts, as the issue's database has them.
const TEN: &str = "\
    CREATE SCHEMA app; \
    CREATE TYPE app.mood AS ENUM ('sad', 'ok'); \
    CREATE DOMAIN app.d_int AS integer CHECK (VALUE > 0); \
    CREATE DOMAIN app.d_text AS text; \
    CREATE DOMAIN app.d_num AS numeric(10,2); \
    CREATE DOMAIN app.d_vc AS varchar(20); \
    CREATE DOMAIN app.d_date AS date; \
    CREATE DOMAIN app.d_ts AS timestamptz; \
    CREATE DOMAIN app.d_bool AS boolean; \
    CREATE DOMAIN app.d_uuid AS uuid; \
    CREATE DOMAIN app.d_json AS jsonb";

fn files(d: &Demo) -> BTreeSet<String> {
    std::fs::read_dir(d.dir.join("schema"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect()
}

fn closing(out: &Output) -> String {
    stdout(out)
        .lines()
        .find(|line| line.starts_with("Pulled "))
        .unwrap_or_else(|| panic!("no closing line: {}", said(out)))
        .to_owned()
}

/// The issue's database: a domain over `bit(3)` beside ten other types. The pull writes the
/// ten and names the eleventh, exits 0 and counts what it wrote; the project passes
/// `validate`; pulled again it reads the same, and after a baseline the plan is empty.
/// **Negative**: a database whose ten types are all fine names nothing as left out.
#[test]
#[ignore = "needs a live PostgreSQL; set PBPS_TEST_PG_DB (see scripts/live-tests-pg.sh)"]
fn a_type_validate_refuses_is_left_out_and_named_and_the_other_ten_are_pulled() {
    let server = server();
    let own = OwnDatabase::new(&server, "pull-type3498-issue");
    let connection = own.connection();
    on_server(connection, TEN);
    let d = Demo::new("pull-type3498-clean");
    let out = succeeds(d.run(&["pull", "--db", connection]));
    assert!(!said(&out).contains("was left out"), "{}", said(&out));
    assert!(
        closing(&out).starts_with("Pulled 0 table(s), 0 module(s), 10 type(s) and 0 extension(s)"),
        "{}",
        closing(&out)
    );

    on_server(connection, "CREATE DOMAIN app.d_bit AS bit(3)");
    let d = Demo::new("pull-type3498-issue");
    let out = d.run(&["pull", "--db", connection]);
    assert_eq!(code(&out), 0, "{}", said(&out));
    let text = said(&out);
    assert!(
        text.contains(
            "type `app.d_bit` was left out: `pbps validate` refuses its declaration — postgres has no type `bit(3)`"
        ),
        "{text}"
    );
    assert!(!text.contains("pull wrote nothing"), "{text}");
    assert!(
        closing(&out).starts_with("Pulled 0 table(s), 0 module(s), 10 type(s) and 0 extension(s)"),
        "{}",
        closing(&out)
    );
    let written = files(&d);
    assert_eq!(written.len(), 10, "{written:?}");
    assert!(!written.iter().any(|f| f.contains("d_bit")), "{written:?}");
    // The project that was written passes `validate`.
    let valid = d.run(&["validate"]);
    assert_eq!(code(&valid), 0, "{}", said(&valid));

    // Pulled again, it is the same project: no file changes and no identity is minted.
    d.commit();
    let again = succeeds(d.run(&["pull", "--force", "--db", connection]));
    assert!(
        said(&again).contains("minted 0 new identities"),
        "{}",
        said(&again)
    );
    let status = std::process::Command::new("git")
        .arg("-C")
        .arg(&d.dir)
        .args(["status", "--porcelain"])
        .output()
        .unwrap();
    assert!(
        status.stdout.is_empty(),
        "{}",
        String::from_utf8_lossy(&status.stdout)
    );
    // Adopted, it plans nothing: the type left out is not a difference of what is declared.
    succeeds(d.run(&["baseline", "--db", connection, "--reason", "adopt"]));
    let plan = d.run(&["plan", "--db", connection]);
    assert_eq!(code(&plan), 0, "{}", said(&plan));
    assert!(stdout(&plan).contains("No changes"), "{}", said(&plan));
}

/// What cannot stand without the refused type goes with it, each named with the type it
/// needed: a domain over it, a table with a column of it or of an array of it, and a table of
/// that domain. **Negative**: a table that does not use any of them is written, with the
/// types it does use, and the project passes `validate`.
#[test]
#[ignore = "needs a live PostgreSQL; set PBPS_TEST_PG_DB (see scripts/live-tests-pg.sh)"]
fn what_needs_a_left_out_type_is_left_out_with_it_and_a_table_that_does_not_is_written() {
    let server = server();
    let own = OwnDatabase::new(&server, "pull-type3498-needs");
    let connection = own.connection();
    on_server(
        connection,
        &format!(
            "{TEN}; \
             CREATE DOMAIN app.d_bit AS bit(3); \
             CREATE DOMAIN app.d_bit2 AS app.d_bit; \
             CREATE TABLE app.direct (id integer PRIMARY KEY, b app.d_bit); \
             CREATE TABLE app.array (id integer PRIMARY KEY, bs app.d_bit[]); \
             CREATE TABLE app.chained (id integer PRIMARY KEY, b app.d_bit2); \
             CREATE TABLE app.plain (id integer PRIMARY KEY, m app.mood, i app.d_int)"
        ),
    );
    let d = Demo::new("pull-type3498-needs");
    let out = d.run(&["pull", "--db", connection]);
    assert_eq!(code(&out), 0, "{}", said(&out));
    let text = said(&out);
    for line in [
        "type `app.d_bit` was left out: `pbps validate` refuses its declaration",
        "type `app.d_bit2` was left out: it is a domain over the type `app.d_bit`, which was left out",
        "table `app.direct` was left out: column `b` is of the type `app.d_bit`, which was left out",
        "table `app.array` was left out: column `bs` is of the type `app.d_bit`, which was left out",
        "table `app.chained` was left out: column `b` is of the type `app.d_bit2`, which was left out",
    ] {
        assert!(text.contains(line), "{line}\n{text}");
    }
    // Counted after the leaving out: one table, ten types.
    assert!(
        closing(&out).starts_with("Pulled 1 table(s), 0 module(s), 10 type(s) and 0 extension(s)"),
        "{}",
        closing(&out)
    );
    let written = files(&d);
    assert!(written.contains("app.plain.yml"), "{written:?}");
    for left in ["direct", "array", "chained", "d_bit"] {
        assert!(
            !written.iter().any(|f| f.contains(left)),
            "{left}: {written:?}"
        );
    }
    // No dangling type: the written table names types that were written.
    let plain = std::fs::read_to_string(d.dir.join("schema/app.plain.yml")).unwrap();
    assert!(
        plain.contains("app.mood") && plain.contains("app.d_int"),
        "{plain}"
    );
    let valid = d.run(&["validate"]);
    assert_eq!(code(&valid), 0, "{}", said(&valid));
}

/// Every file of the project but git's, to compare a refused pull with what it started from.
fn snapshot(d: &Demo) -> std::collections::BTreeMap<std::path::PathBuf, Vec<u8>> {
    fn walk(
        dir: &std::path::Path,
        out: &mut std::collections::BTreeMap<std::path::PathBuf, Vec<u8>>,
    ) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.file_name().is_some_and(|n| n == ".git") {
                continue;
            }
            if path.is_dir() {
                walk(&path, out);
            } else {
                let bytes = std::fs::read(&path).unwrap();
                out.insert(path, bytes);
            }
        }
    }
    let mut out = Default::default();
    walk(&d.dir, &mut out);
    out
}

/// A managed project: pulled, recorded and committed.
fn managed(label: &str, connection: &str) -> Demo {
    let d = Demo::new(label);
    succeeds(d.run(&["pull", "--db", connection]));
    d.commit();
    succeeds(d.run(&["baseline", "--db", connection, "--reason", "adopt"]));
    d
}

/// A table or type that has a recorded identity and is now left out of the pull EXISTS in the
/// database: hidden, not absent. `pull --force` refuses whole before it publishes anything
/// (declarations and identity files byte-equal), says the object exists and why it was left out,
/// and does not speak of a drop; and a fresh adoption of the same database still skips and
/// names it (DEC-3498.2). Three causes: a column of a type the dialect cannot spell (the kind
/// that already existed), a column of a domain this pass leaves out, and a recorded type that
/// becomes refused. A trigger hangs off the managed table: it goes unpublished with the rest.
/// **Negative**: a table that really disappeared is still a drop to be decided.
#[test]
#[ignore = "needs a live PostgreSQL; set PBPS_TEST_PG_DB (see scripts/live-tests-pg.sh)"]
fn a_recorded_table_or_type_that_is_left_out_is_refused_whole_and_not_read_as_absent() {
    let server = server();
    let table = "CREATE SCHEMA app; \
        CREATE TABLE app.t (id integer PRIMARY KEY, n integer); \
        CREATE FUNCTION app.noop() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RETURN NEW; END $$; \
        CREATE TRIGGER trg BEFORE INSERT ON app.t FOR EACH ROW EXECUTE FUNCTION app.noop()";
    let refused = |label: &str, setup: &str, change: &str, says: &[&str]| {
        let own = OwnDatabase::new(&server, label);
        let connection = own.connection();
        on_server(connection, setup);
        let d = managed(label, connection);
        on_server(connection, change);
        let before = snapshot(&d);
        let out = d.run(&["pull", "--force", "--db", connection]);
        let text = said(&out);
        assert_eq!(code(&out), 1, "{text}");
        for line in says {
            assert!(text.contains(line), "{line}\n{text}");
        }
        assert!(
            !text.contains("drop-table") && !text.contains("disappeared"),
            "{text}"
        );
        assert!(!text.contains("is absent"), "{text}");
        assert_eq!(snapshot(&d), before, "nothing is published: {text}");
        (own, d)
    };
    let (own, d) = refused(
        "pull-type3498-hidden-a",
        table,
        "ALTER TABLE app.t ADD COLUMN b bit(3)",
        &[
            "table `app.t` exists in the database and was left out of the pull",
            "Pull reads the database, not the declarations, so editing them does not help: remove what is named above in the database, then run the same pull again",
        ],
    );
    // The sentence is true: with the condition gone from the database the same pull succeeds.
    on_server(own.connection(), "ALTER TABLE app.t DROP COLUMN b");
    let out = d.run(&["pull", "--force", "--db", own.connection()]);
    assert_eq!(code(&out), 0, "{}", said(&out));
    let (own, _) = refused(
        "pull-type3498-hidden-b",
        table,
        "CREATE DOMAIN app.d_bit AS bit(3); ALTER TABLE app.t ADD COLUMN b app.d_bit",
        &[
            "table `app.t` exists in the database and was left out of the pull: column `b` is of the type `app.d_bit`",
        ],
    );
    // A fresh adoption of that database still skips the table and names it.
    let fresh = Demo::new("pull-type3498-hidden-fresh");
    let out = fresh.run(&["pull", "--db", own.connection()]);
    assert_eq!(code(&out), 0, "{}", said(&out));
    assert!(
        said(&out).contains("table `app.t` was left out"),
        "{}",
        said(&out)
    );
    refused(
        "pull-type3498-hidden-c",
        "CREATE SCHEMA app; CREATE DOMAIN app.d_x AS text; CREATE TABLE app.t (id integer PRIMARY KEY)",
        "DROP DOMAIN app.d_x; CREATE DOMAIN app.d_x AS bit(3)",
        &[
            "type `app.d_x` exists in the database and was left out of the pull: `pbps validate` refuses its declaration",
        ],
    );
    // Negative: a table that is gone is a drop to be decided, as before.
    let own = OwnDatabase::new(&server, "pull-type3498-hidden-gone");
    on_server(own.connection(), table);
    let d = managed("pull-type3498-hidden-gone", own.connection());
    on_server(own.connection(), "DROP TABLE app.t");
    let out = d.run(&["pull", "--force", "--db", own.connection()]);
    assert_eq!(code(&out), 2, "{}", said(&out));
    assert!(said(&out).contains("disappeared"), "{}", said(&out));
    assert!(
        !said(&out).contains("exists in the database"),
        "{}",
        said(&out)
    );
}

/// The negative of the hiding rule (DEC-3498.2, DEC-1533.1): a recorded partition of a parent
/// that `--partitions-external` hands to another tool is a drop decision by design, not a table
/// left out of the pull. The pull rewrites the parent's declaration and asks for `drop-table`
/// with a reason for each partition; it does not say a table exists and was left out.
#[test]
#[ignore = "needs a live PostgreSQL; set PBPS_TEST_PG_DB (see scripts/live-tests-pg.sh)"]
fn a_recorded_partition_handed_to_an_external_manager_still_asks_for_its_drop_reason() {
    let server = server();
    let own = OwnDatabase::new(&server, "pull-type3498-external");
    let connection = own.connection();
    on_server(
        connection,
        "CREATE SCHEMA app; \
         CREATE TABLE app.ev (id integer, ts date NOT NULL) PARTITION BY RANGE (ts); \
         CREATE TABLE app.ev_2026 PARTITION OF app.ev FOR VALUES FROM ('2026-01-01') TO ('2027-01-01')",
    );
    let d = managed("pull-type3498-external", connection);
    let out = d.run(&[
        "pull",
        "--force",
        "--partitions-external",
        "app.ev",
        "--db",
        connection,
    ]);
    let text = said(&out);
    assert_eq!(code(&out), 2, "{text}");
    assert!(
        text.contains(
            "table app.ev_2026 disappeared from the declarations, but a drop must record why"
        ),
        "{text}"
    );
    assert!(
        !text.contains("exists in the database and was left out"),
        "{text}"
    );
}

/// Relations share one namespace, so a recorded table that is dropped and replaced by a view of
/// its name is GONE, not left out: the limitation the view carries is not the table's
/// (DEC-3498.2). Two views: a materialized view with an index the model does not hold (not held at all:
/// an unmanaged module) and a plain view with a column default (held, with a limitation of its
/// own). Each goes the drop way and asks for the reason. (The negative, a table that exists and is
/// left out being refused as hidden, is the neighbouring test above.)
#[test]
#[ignore = "needs a live PostgreSQL; set PBPS_TEST_PG_DB (see scripts/live-tests-pg.sh)"]
fn a_recorded_table_replaced_by_a_view_of_its_name_is_dropped_and_not_read_as_left_out() {
    let server = server();
    let replaced = |label: &str, replacement: &str| {
        let own = OwnDatabase::new(&server, label);
        let connection = own.connection();
        on_server(
            connection,
            "CREATE SCHEMA app; CREATE TABLE app.t (id integer PRIMARY KEY, n integer)",
        );
        let d = managed(label, connection);
        on_server(connection, &format!("DROP TABLE app.t; {replacement}"));
        let out = d.run(&["pull", "--force", "--db", connection]);
        let text = said(&out);
        assert_eq!(code(&out), 2, "{label}: {text}");
        assert!(
            text.contains(
                "table app.t disappeared from the declarations, but a drop must record why"
            ),
            "{label}: {text}"
        );
        assert!(
            !text.contains("exists in the database and was left out"),
            "{label}: {text}"
        );
    };
    replaced(
        "pull-type3498-matview",
        "CREATE MATERIALIZED VIEW app.t AS SELECT 1 AS id",
    );
    replaced(
        "pull-type3498-view-default",
        "CREATE VIEW app.t AS SELECT 1 AS id; ALTER VIEW app.t ALTER COLUMN id SET DEFAULT 7",
    );
}

/// What unblocks a refused pull belongs to the REASON (DEC-3498.2). A recorded table that gains
/// columns of installed but unmanaged extensions' types is left out for that, and the same pull
/// is refused with the opt-in remedy: the flags are to be ADDED to the pull the user ran (the
/// printed words are followed literally here: the same command, `--force` and target kept, plus
/// the flags), never a bare command, and "change the database" is not said; declarations and
/// identity files byte-equal. With every provider named, the retry takes the table back; so does
/// a declaration of each; neither changes the database. With only one of two managed, the retry
/// is refused again and names the other. **Negative**: a table left out for a fact about the
/// database (the neighbouring test) is told to change the database, never to manage an extension.
#[test]
#[ignore = "needs a live PostgreSQL; set PBPS_TEST_PG_DB (see scripts/live-tests-pg.sh)"]
fn a_recorded_table_left_out_for_an_unmanaged_extension_is_restored_by_managing_it() {
    let server = server();
    // A recorded table with a column of each extension's type, then refused.
    let refused = |label: &str, columns: &str, flags: &str| {
        let own = OwnDatabase::new(&server, label);
        let connection = own.connection().to_owned();
        on_server(
            &connection,
            "CREATE SCHEMA app; CREATE TABLE app.t (id integer PRIMARY KEY)",
        );
        let d = managed(label, &connection);
        on_server(
            &connection,
            &format!(
                "CREATE EXTENSION citext SCHEMA public; CREATE EXTENSION hstore SCHEMA public; \
                 ALTER TABLE app.t {columns}"
            ),
        );
        let before = snapshot(&d);
        let out = d.run(&["pull", "--force", "--db", &connection]);
        let text = said(&out);
        assert_eq!(code(&out), 1, "{label}: {text}");
        assert!(
            text.contains("table `app.t` exists in the database and was left out of the pull")
                && text.contains(&format!("Add {flags} to the same pull command")),
            "{label}: {text}"
        );
        assert!(
            !text.contains("pbps pull --extension citext --extension"),
            "no bare command: {text}"
        );
        assert!(
            !text.contains("remove what is named above in the database"),
            "{text}"
        );
        assert_eq!(snapshot(&d), before, "nothing is published: {text}");
        (own, d, connection)
    };
    // One provider: the same command plus the flag.
    let (_own, d, connection) = refused(
        "pull-type3498-ext-flag",
        "ADD c public.citext",
        "--extension citext",
    );
    let out = d.run(&[
        "pull",
        "--force",
        "--extension",
        "citext",
        "--db",
        &connection,
    ]);
    assert_eq!(code(&out), 0, "{}", said(&out));
    // A declared extension, no flag.
    let (_own, d, connection) = refused(
        "pull-type3498-ext-declared",
        "ADD c public.citext",
        "--extension citext",
    );
    std::fs::write(
        d.dir.join("schema").join("citext.yml"),
        "extension: citext\nschema: public\nversion: '1.4'\n",
    )
    .unwrap();
    let out = d.run(&["pull", "--force", "--db", &connection]);
    assert_eq!(code(&out), 0, "{}", said(&out));
    // Two providers: all flags are said together; one alone is refused again and names the other.
    let (_own, d, connection) = refused(
        "pull-type3498-ext-two",
        "ADD c public.citext, ADD h public.hstore",
        "--extension citext --extension hstore",
    );
    let out = d.run(&[
        "pull",
        "--force",
        "--extension",
        "citext",
        "--db",
        &connection,
    ]);
    let text = said(&out);
    assert_eq!(code(&out), 1, "{text}");
    assert!(
        text.contains("Add --extension hstore to the same pull command"),
        "{text}"
    );
    let out = d.run(&[
        "pull",
        "--force",
        "--extension",
        "citext",
        "--extension",
        "hstore",
        "--db",
        &connection,
    ]);
    assert_eq!(code(&out), 0, "{}", said(&out));
}

/// A table an adoption pass leaves out leaves the foreign keys that point at it where the
/// database holds them (#3498 rounds 6 and 7, DEC-3498.3): the pull is an adoption decision
/// of its own, and `baseline` and `plan` read the catalog again, so a key taken out of the
/// child here would be recorded by the baseline and dropped by the next plan. So the child is
/// written WITH the key, and the pull names it (one warning, the key and the left-out table,
/// no recreation text); the project loads and passes `validate`, adopted it plans NOTHING (no
/// drop and no add of the key), and pulled again it is the same project, no identity minted.
/// For a refused domain and for an unmanaged extension's type. **Negative**: a key to a table
/// that stays is not mentioned.
#[test]
#[ignore = "needs a live PostgreSQL; set PBPS_TEST_PG_DB (see scripts/live-tests-pg.sh)"]
fn a_foreign_key_to_a_table_that_is_left_out_is_kept_and_named() {
    let server = server();
    for (label, parent_column, setup) in [
        (
            "pull-type3498-fk-type",
            "b app.d_bit",
            "CREATE SCHEMA app; CREATE DOMAIN app.d_bit AS bit(3)",
        ),
        (
            "pull-type3498-fk-provider",
            "b public.citext",
            "CREATE SCHEMA app; CREATE EXTENSION citext SCHEMA public",
        ),
    ] {
        let own = OwnDatabase::new(&server, label);
        let connection = own.connection();
        on_server(connection, setup);
        on_server(
            connection,
            &format!(
                "CREATE TABLE app.p (id integer PRIMARY KEY, {parent_column}); \
                 CREATE TABLE app.keep (id integer PRIMARY KEY); \
                 CREATE TABLE app.c (id integer PRIMARY KEY, pid integer REFERENCES app.p(id)); \
                 CREATE TABLE app.c_keep (id integer PRIMARY KEY, kid integer REFERENCES app.keep(id))"
            ),
        );
        let d = Demo::new(label);
        let out = d.run(&["pull", "--db", connection]);
        let text = said(&out);
        assert_eq!(code(&out), 0, "{label}: {text}");
        assert!(
            text.contains("table `app.p` was left out")
                && text.contains(
                    "foreign key `c_pid_fkey` on `app.c` references the table `app.p`, which \
                     this pull left out ("
                )
                && text.contains("). The key is kept as the database holds it")
                && !text.contains("The key was"),
            "{label}: {text}"
        );
        assert!(!text.contains("c_keep_kid_fkey"), "{label}: {text}");
        let schema = d.dir.join("schema");
        let child = std::fs::read_to_string(schema.join("app.c.yml")).unwrap();
        assert!(child.contains("references: app.p(id)"), "{label}: {child}");
        let kept = std::fs::read_to_string(schema.join("app.c_keep.yml")).unwrap();
        assert!(kept.contains("references: app.keep(id)"), "{label}: {kept}");
        let valid = d.run(&["validate"]);
        assert_eq!(code(&valid), 0, "{label}: {}", said(&valid));
        // Adopted, it plans nothing: the key is neither dropped nor added.
        d.commit();
        succeeds(d.run(&["baseline", "--db", connection, "--reason", "adopt"]));
        let plan = d.run(&["plan", "--db", connection]);
        assert_eq!(code(&plan), 0, "{label}: {}", said(&plan));
        assert!(
            stdout(&plan).contains("No changes"),
            "{label}: {}",
            said(&plan)
        );
        assert!(
            !said(&plan).contains("foreign key"),
            "{label}: {}",
            said(&plan)
        );
        // Pulled again, the same project.
        let again = succeeds(d.run(&["pull", "--force", "--db", connection]));
        assert!(
            said(&again).contains("minted 0 new identities"),
            "{label}: {}",
            said(&again)
        );
        let status = std::process::Command::new("git")
            .arg("-C")
            .arg(&d.dir)
            .args(["status", "--porcelain"])
            .output()
            .unwrap();
        assert!(
            status.stdout.is_empty(),
            "{label}: {}",
            String::from_utf8_lossy(&status.stdout)
        );
    }
}

/// The retry a left-out table's remedy names must be ONE retry (rounds 8 and 9 of #3511). An
/// UNFORCED `pull` on a project with recorded identities reaches the identity refusal before the
/// overwrite refusal, so whichever remedy is taken (the flag, the declared extension, a change
/// to the database) the next unforced pull ends at the overwrite refusal. The message says so
/// ONCE, for every alternative; each alternative followed literally plus `--force` succeeds, and
/// without it is refused for the overwrite. **Negative**: a pull that already has `--force` is
/// not told to add it.
#[test]
#[ignore = "needs a live PostgreSQL; set PBPS_TEST_PG_DB (see scripts/live-tests-pg.sh)"]
fn an_unforced_pull_refused_for_a_left_out_table_names_force_in_its_remedy() {
    let server = server();
    // A recorded project that holds a recorded TYPE, as an unforced pull then reaches the
    // identity refusal first; then `change` makes the table's trouble.
    let refused = |label: &str, change: &str, force: bool| {
        let own = OwnDatabase::new(&server, label);
        let connection = own.connection().to_owned();
        on_server(
            &connection,
            "CREATE SCHEMA app; CREATE TYPE app.mood AS ENUM ('a', 'b'); \
             CREATE TABLE app.base (id integer); CREATE TABLE app.t (id integer PRIMARY KEY)",
        );
        let d = managed(label, &connection);
        on_server(&connection, change);
        let before = snapshot(&d);
        let mut args = vec!["pull", "--db", &connection];
        if force {
            args.push("--force");
        }
        let out = d.run(&args);
        let text = said(&out);
        assert_eq!(code(&out), 1, "{label}: {text}");
        assert!(
            text.contains("pull could not mint identities"),
            "{label}: {text}"
        );
        assert_eq!(
            snapshot(&d),
            before,
            "{label}: nothing is published: {text}"
        );
        (own, d, connection, text)
    };
    let sentence = "Whichever you choose, the next pull also needs --force";
    let overwrite = "pull would overwrite them";
    // The extension to manage, by the flag: unforced it ends at the overwrite refusal.
    let citext = "CREATE EXTENSION citext SCHEMA public; ALTER TABLE app.t ADD c public.citext";
    let (_own, d, connection, text) = refused("pull-type3498-force-ext", citext, false);
    assert!(
        text.contains("Add --extension citext to the same pull command") && text.contains(sentence),
        "{text}"
    );
    let out = d.run(&["pull", "--db", &connection, "--extension", "citext"]);
    assert!(said(&out).contains(overwrite), "{}", said(&out));
    let out = d.run(&[
        "pull",
        "--db",
        &connection,
        "--force",
        "--extension",
        "citext",
    ]);
    assert_eq!(code(&out), 0, "{}", said(&out));
    // The extension to manage, by declaring it: the same.
    let (_own, d, connection, text) = refused("pull-type3498-force-decl", citext, false);
    assert!(text.contains(sentence), "{text}");
    std::fs::write(
        d.dir.join("schema").join("citext.yml"),
        "extension: citext\nschema: public\nversion: '1.4'\n",
    )
    .unwrap();
    let out = d.run(&["pull", "--db", &connection]);
    assert!(said(&out).contains(overwrite), "{}", said(&out));
    let out = d.run(&["pull", "--db", &connection, "--force"]);
    assert_eq!(code(&out), 0, "{}", said(&out));
    // A fact of the database to change.
    let inherit = "ALTER TABLE app.t INHERIT app.base";
    let (_own, d, connection, text) = refused("pull-type3498-force-db", inherit, false);
    assert!(
        text.contains("then run the same pull again") && text.contains(sentence),
        "{text}"
    );
    on_server(&connection, "ALTER TABLE app.t NO INHERIT app.base");
    let out = d.run(&["pull", "--db", &connection]);
    assert!(said(&out).contains(overwrite), "{}", said(&out));
    let out = d.run(&["pull", "--db", &connection, "--force"]);
    assert_eq!(code(&out), 0, "{}", said(&out));
    // Negative: a forced pull is not told to add what it has.
    let (_own, _d, _connection, text) = refused("pull-type3498-force-neg-ext", citext, true);
    assert!(
        text.contains("Add --extension citext to the same pull command"),
        "{text}"
    );
    assert!(!text.contains("--force"), "{text}");
    let (_own, _d, _connection, text) = refused("pull-type3498-force-neg-db", inherit, true);
    assert!(text.contains("then run the same pull again"), "{text}");
    assert!(!text.contains("--force"), "{text}");
}

/// A key to a partition handed over by `--partitions-external` never reaches the kept-key
/// warning (round 9 of #3511): that partition has no warning of its own, so a warning pointing at
/// one would point at nothing, but the READER drops such a key itself, in its own words, since
/// the partition's uniqueness is not read. Measured here, so the claim is checked and not
/// assumed. **Negative**: a key to the parent, which stays, is kept and not mentioned.
#[test]
#[ignore = "needs a live PostgreSQL; set PBPS_TEST_PG_DB (see scripts/live-tests-pg.sh)"]
fn a_key_to_a_partition_handed_to_an_external_manager_is_dropped_by_the_reader_not_kept() {
    let server = server();
    let own = OwnDatabase::new(&server, "pull-type3498-external-key");
    let connection = own.connection();
    on_server(
        connection,
        "CREATE SCHEMA app; \
         CREATE TABLE app.ev (id integer, ts date NOT NULL, PRIMARY KEY (id, ts)) \
           PARTITION BY RANGE (ts); \
         CREATE TABLE app.ev_2026 PARTITION OF app.ev FOR VALUES FROM ('2026-01-01') TO ('2027-01-01'); \
         CREATE TABLE app.c_part (id integer, ts date NOT NULL, \
           FOREIGN KEY (id, ts) REFERENCES app.ev_2026 (id, ts)); \
         CREATE TABLE app.c_parent (id integer, ts date NOT NULL, \
           FOREIGN KEY (id, ts) REFERENCES app.ev (id, ts))",
    );
    let d = Demo::new("pull-type3498-external-key");
    let out = d.run(&[
        "pull",
        "--partitions-external",
        "app.ev",
        "--db",
        connection,
    ]);
    let text = said(&out);
    assert_eq!(code(&out), 0, "{text}");
    assert!(
        text.contains("foreign key `c_part_id_ts_fkey` on `app.c_part` is enforced against a uniqueness on the referenced table that this pull left out"),
        "{text}"
    );
    assert!(
        !text.contains("which this pull left out (") && !text.contains("its own warning"),
        "{text}"
    );
    assert!(!text.contains("c_parent_id_ts_fkey"), "{text}");
    let file = std::fs::read_to_string(d.dir.join("schema").join("app.c_parent.yml")).unwrap();
    assert!(file.contains("app.ev"), "{file}");
}

/// A recorded partition whose parent pg_partman STARTS to maintain is a table the pull left
/// out, not one the user handed over (round 10 of #3511): the pull found the parent in
/// pg_partman's catalog and nobody asked for it, so `pull --force` without
/// `--partitions-external` refuses whole and names the flag, with declarations and identity
/// files byte-equal. It used to write the parent without the partition and ask for a drop
/// reason (measured identical on the merge base). **Negative**: the same tree with the parent
/// NAMED is handed over as before, a drop decision with a reason.
#[test]
#[ignore = "needs a live PostgreSQL with pg_partman; set PBPS_TEST_PG_DB (see scripts/live-tests-pg.sh)"]
fn a_recorded_partition_that_pg_partman_starts_to_maintain_is_refused_and_a_named_parent_is_handed_over()
 {
    let server = server();
    let own = OwnDatabase::new(&server, "pull-type3498-partman");
    let connection = own.connection().to_owned();
    on_server(
        &connection,
        "CREATE SCHEMA app; CREATE SCHEMA partman; CREATE EXTENSION pg_partman SCHEMA partman; \
         CREATE TABLE app.ev (id integer NOT NULL, ts timestamptz NOT NULL) PARTITION BY RANGE (ts); \
         CREATE TABLE app.ev_2020 PARTITION OF app.ev \
             FOR VALUES FROM ('2020-01-01') TO ('2020-02-01')",
    );
    let d = managed("pull-type3498-partman", &connection);
    on_server(
        &connection,
        "SELECT partman.create_parent(p_parent_table := 'app.ev', p_control := 'ts', \
             p_interval := '1 month')",
    );
    let before = snapshot(&d);
    let out = d.run(&["pull", "--force", "--db", &connection]);
    let text = said(&out);
    assert_eq!(code(&out), 1, "{text}");
    assert!(
        text.contains("pull could not mint identities")
            && text.contains("table `app.ev_2020` exists in the database and was left out")
            && text.contains("Add --partitions-external app.ev to the same pull command"),
        "{text}"
    );
    assert!(!text.contains("a drop must record why"), "{text}");
    assert_eq!(snapshot(&d), before, "nothing is published: {text}");
    // Negative: named, the partitions are handed over by request and a recorded one is a drop
    // decision, as it always was.
    let out = d.run(&[
        "pull",
        "--force",
        "--partitions-external",
        "app.ev",
        "--db",
        &connection,
    ]);
    let text = said(&out);
    assert_eq!(code(&out), 2, "{text}");
    assert!(
        text.contains(
            "table app.ev_2020 disappeared from the declarations, but a drop must record why"
        ) && !text.contains("exists in the database and was left out"),
        "{text}"
    );
}
