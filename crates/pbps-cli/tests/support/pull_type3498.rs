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
