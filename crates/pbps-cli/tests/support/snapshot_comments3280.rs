//! `snapshot` and `verify` agree about a comment written outside the declarations (#3280,
//! DEC-3280.1): a comment on a held table, column or index is no drift for either, and a real
//! structural drift is still refused by `snapshot` and named by `verify`. Each case runs on
//! both pinned engines.
use super::{
    Demo, OwnDatabase, code, latest_snapshot, on_server, scalar, server, stderr, stdout, succeeds,
};

fn servers(mut check: impl FnMut(&str)) {
    for variable in ["PBPS_TEST_PG_OLD_DB", "PBPS_TEST_PG_DB"] {
        check(&std::env::var(variable).expect(variable));
    }
}

fn said(output: &std::process::Output) -> String {
    format!("{}{}", stdout(output), stderr(output))
}

/// A table with a declared (pulled) comment on one column, a plain table, and a held index on
/// each: nothing else is commented, so every other comment below is written by hand.
const SETUP: &str = "CREATE SCHEMA app; \
    CREATE TABLE app.docs (id integer PRIMARY KEY, body text); \
    COMMENT ON COLUMN app.docs.body IS 'the body'; \
    CREATE INDEX docs_body ON app.docs (body); \
    CREATE TABLE app.plain (id integer PRIMARY KEY, label text); \
    CREATE INDEX plain_label ON app.plain (label)";

/// The ledger entries the database holds.
fn entries(connection: &str) -> i64 {
    scalar(connection, "SELECT count(*) FROM public.__pbps_state")
}

/// Both commands accept the database as it is: `verify` reports no drift and `snapshot` records
/// it without `--force`, adding one entry.
fn both_accept(d: &Demo, connection: &str, what: &str) {
    let verified = succeeds(d.run(&["verify", "--db", connection]));
    assert!(
        said(&verified).contains("No drift"),
        "{what}: {}",
        said(&verified)
    );
    let before = entries(connection);
    succeeds(d.run(&["snapshot", "--db", connection]));
    assert_eq!(entries(connection), before + 1, "{what}: one entry added");
}

/// Both commands refuse a structural drift: `verify` exits 2 and names it, `snapshot` refuses
/// without `--force` and records nothing.
fn both_refuse(d: &Demo, connection: &str, named: &str, what: &str) {
    let drifted = d.run(&["verify", "--db", connection]);
    assert_eq!(code(&drifted), 2, "{what}: {}", said(&drifted));
    assert!(said(&drifted).contains(named), "{what}: {}", said(&drifted));
    let before = entries(connection);
    let refused = d.run(&["snapshot", "--db", connection]);
    assert_ne!(code(&refused), 0, "{what}: {}", said(&refused));
    assert!(
        said(&refused).contains("differs from the state recorded"),
        "{what}: {}",
        said(&refused)
    );
    assert_eq!(entries(connection), before, "{what}: nothing recorded");
}

/// The project, pulled and adopted, on a database of its own.
fn adopted(connection: &str, name: &str) -> Demo {
    on_server(connection, SETUP);
    let d = Demo::new(name);
    succeeds(d.run(&["pull", "--db", connection]));
    d.commit();
    succeeds(d.run(&["baseline", "--db", connection, "--reason", "adopt"]));
    d
}

/// A comment written by hand on a held table and on a held column is no drift for `verify` and
/// no difference for `snapshot`, which records it; the project's own column comment, rewritten
/// or removed by hand, is the same for both (`verify` never reads a comment, declared or not,
/// DEC-2729.1). Negative: with a comment beside it, a column added by hand is still drift for
/// both.
#[test]
#[ignore = "needs PostgreSQL 18 and 16; set PBPS_TEST_PG_DB and PBPS_TEST_PG_OLD_DB"]
fn snapshot_agrees_with_verify_about_a_table_or_column_comment_written_by_hand() {
    let _ = server();
    servers(|url| {
        let own = OwnDatabase::new(url, "snapshot-comments-table");
        let connection = own.connection();
        let d = adopted(connection, "snapshot-comments-table");

        on_server(
            connection,
            "COMMENT ON TABLE app.plain IS 'ops table'; \
             COMMENT ON COLUMN app.plain.label IS 'ops column'",
        );
        both_accept(&d, connection, "undeclared comments");
        let recorded = latest_snapshot(connection).schema;
        let plain = &recorded.tables[&pbps_model::TableName::new("app", "plain")];
        assert_eq!(
            plain.description.as_ref().map(|t| t.raw()),
            Some("ops table"),
            "the snapshot records what the database holds"
        );

        on_server(
            connection,
            "COMMENT ON COLUMN app.docs.body IS 'rewritten by hand'",
        );
        both_accept(&d, connection, "a declared comment edited by hand");
        on_server(connection, "COMMENT ON COLUMN app.docs.body IS NULL");
        both_accept(&d, connection, "a declared comment removed by hand");

        // Negative: a real change is still drift, comment or not.
        on_server(
            connection,
            "COMMENT ON TABLE app.plain IS 'another note'; \
             ALTER TABLE app.plain ADD COLUMN extra text",
        );
        both_refuse(&d, connection, "extra", "a column added by hand");
        on_server(connection, "ALTER TABLE app.plain DROP COLUMN extra");
        both_accept(&d, connection, "the column dropped again");
    });
}

/// The same for a comment on a held index. Negative: an index dropped by hand, with a comment on
/// it first, is still drift for both.
#[test]
#[ignore = "needs PostgreSQL 18 and 16; set PBPS_TEST_PG_DB and PBPS_TEST_PG_OLD_DB"]
fn snapshot_agrees_with_verify_about_an_index_comment_written_by_hand() {
    let _ = server();
    servers(|url| {
        let own = OwnDatabase::new(url, "snapshot-comments-index");
        let connection = own.connection();
        let d = adopted(connection, "snapshot-comments-index");

        on_server(
            connection,
            "COMMENT ON INDEX app.plain_label IS 'ops index'; \
             COMMENT ON INDEX app.docs_body IS 'ops index too'",
        );
        both_accept(&d, connection, "undeclared index comments");
        on_server(connection, "COMMENT ON INDEX app.docs_body IS NULL");
        both_accept(&d, connection, "an index comment removed by hand");

        on_server(
            connection,
            "COMMENT ON INDEX app.plain_label IS 'a last note'; DROP INDEX app.plain_label",
        );
        both_refuse(&d, connection, "plain_label", "an index dropped by hand");
    });
}
