//! #2794: the report-only census on SQL Server, named by `pull` and by a connected
//! plan as `plan.unheld-object` (DEC-2794.1). Each claim about what the engine
//! answers is measured here and nowhere else, so a failure prints what the pull
//! and the plan said.
use super::{Demo, OwnDatabase, after_test_on_server, code, on_server, stderr, stdout, with_key};
use std::process::Output;

use crate::cli_helpers::ok;

const ID: &str = "plan.unheld-object";
/// How the notice of a login without the database grant begins.
const HIDDEN_NOTICE: &str = "does not hold database VIEW DEFINITION";
const TABLE: &str =
    "CREATE TABLE dbo.ordinary (id int NOT NULL, CONSTRAINT pk_ordinary PRIMARY KEY (id));";

fn sentence(kind: &str, identity: &str) -> String {
    format!(
        "{kind} `{identity}` is not held by this model; it is left out of the pull and schema comparison"
    )
}

/// What a command said, for an assertion message.
fn said(o: &Output) -> String {
    format!(
        "exit {}\nstdout:\n{}\nstderr:\n{}",
        code(o),
        stdout(o),
        stderr(o)
    )
}

/// What the census said in a pull's stderr (`warning: <sentence>` lines): one
/// sentence per object, and the notice of a login that cannot see them all.
fn pulled_notices(o: &Output) -> Vec<String> {
    let mut found: Vec<String> = stderr(o)
        .lines()
        .filter_map(|line| line.trim_start().strip_prefix("warning: "))
        .filter(|line| line.contains("is not held by this model") || line.contains(HIDDEN_NOTICE))
        .map(str::to_owned)
        .collect();
    found.sort();
    found
}

/// Pulls `connection` into a new project, commits it, records the baseline and
/// plans against it: the pull's output and the plan's JSON.
fn pull_then_plan(slug: &str, connection: &str) -> (Output, String) {
    let d = Demo::new(slug);
    let pull = d.run(&["pull", "--db", connection]);
    assert_eq!(code(&pull), 0, "{}", said(&pull));
    d.commit();
    ok(d.run(&["baseline", "--db", connection, "--reason", "adopt"]));
    let plan = d.run(&["plan", "--db", connection, "--format", "json"]);
    assert_eq!(code(&plan), 0, "{}", said(&plan));
    let json = format!("{}{}", stdout(&plan), stderr(&plan));
    (pull, json)
}

/// One kind, created beside the ordinary table: named once by the pull and once
/// by a connected plan, by the same sentence.
fn check(slug: &str, setup: &[&str], kind: &str, identity: &str) {
    let server = super::server();
    let own = OwnDatabase::new(&server, &format!("census2794_{slug}"));
    on_server(own.connection(), TABLE);
    for batch in setup {
        on_server(own.connection(), batch);
    }
    let (pull, json) = pull_then_plan(&format!("census2794-{slug}"), own.connection());
    let wanted = sentence(kind, identity);
    let named: Vec<String> = pulled_notices(&pull)
        .into_iter()
        .filter(|line| line.starts_with(kind))
        .collect();
    assert_eq!(named, std::slice::from_ref(&wanted), "{}", said(&pull));
    assert!(
        json.contains(ID),
        "the plan names no census object:\n{json}"
    );
    assert_eq!(json.matches(&wanted).count(), 1, "{json}");
}

#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn a_sequence_beside_a_table_is_named_by_pull_and_by_a_connected_plan() {
    check(
        "sequence",
        &["CREATE SEQUENCE dbo.census_seq AS int START WITH 1;"],
        "sequence",
        "dbo.census_seq",
    );
}

#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn a_synonym_beside_a_table_is_named_by_pull_and_by_a_connected_plan() {
    check(
        "synonym",
        &["CREATE SYNONYM dbo.census_syn FOR dbo.ordinary;"],
        "synonym",
        "dbo.census_syn",
    );
}

#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn a_user_defined_table_type_beside_a_table_is_named_by_pull_and_by_a_connected_plan() {
    check(
        "table-type",
        &["CREATE TYPE dbo.census_tt AS TABLE (id int);"],
        "user-defined table type",
        "dbo.census_tt",
    );
}

#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn a_security_policy_beside_a_table_is_named_by_pull_and_by_a_connected_plan() {
    // The predicate function is a module the pull declares; only the policy is the census's.
    check(
        "policy",
        &[
            "CREATE FUNCTION dbo.census_pred(@id int) RETURNS TABLE WITH SCHEMABINDING \
             AS RETURN SELECT 1 AS ok;",
            "CREATE SECURITY POLICY dbo.census_pol ADD FILTER PREDICATE \
             dbo.census_pred(id) ON dbo.ordinary WITH (STATE = OFF);",
        ],
        "security policy",
        "dbo.census_pol",
    );
}

#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn a_database_ddl_trigger_beside_a_table_is_named_by_pull_and_by_a_connected_plan() {
    // An event the pull and the baseline never raise, so the trigger stays idle.
    check(
        "ddl-trigger",
        &["CREATE TRIGGER census_trg ON DATABASE FOR DROP_SYNONYM AS PRINT 'census';"],
        "database DDL trigger",
        "census_trg",
    );
}

#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn a_database_with_none_of_the_kinds_reports_no_census_object() {
    let server = super::server();
    let own = OwnDatabase::new(&server, "census2794_none");
    on_server(own.connection(), TABLE);
    let (pull, json) = pull_then_plan("census2794-none", own.connection());
    let notices = pulled_notices(&pull);
    assert!(notices.is_empty(), "{notices:?}\n{}", said(&pull));
    assert!(
        !stderr(&pull).contains("VIEW DEFINITION"),
        "{}",
        said(&pull)
    );
    assert_eq!(json.matches(ID).count(), 0, "{json}");
}

/// A login that can read the `dbo` schema and holds no database `VIEW DEFINITION`
/// names what it can see and is told, once, that it cannot see the rest; the
/// administrator's pull of the same database names both and says nothing of the grant.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn a_login_without_view_definition_names_what_it_sees_and_says_it_cannot_see_the_rest() {
    let server = super::server();
    let own = OwnDatabase::new(&server, "census2794_hidden");
    let login = format!("pbps_census2794_{}", std::process::id());
    // Not a secret: this login exists for one test inside a throwaway container.
    let password = "pbpsLeastPrivilege!1";
    on_server(
        &server,
        &format!(
            "USE master; \
             IF SUSER_ID('{login}') IS NOT NULL DROP LOGIN [{login}]; \
             CREATE LOGIN [{login}] WITH PASSWORD = '{password}', CHECK_POLICY = OFF;"
        ),
    );
    on_server(own.connection(), TABLE);
    on_server(own.connection(), "CREATE SCHEMA hid;");
    on_server(
        own.connection(),
        "CREATE SYNONYM dbo.seen_syn FOR dbo.ordinary;",
    );
    on_server(
        own.connection(),
        "CREATE SYNONYM hid.unseen_syn FOR dbo.ordinary;",
    );
    on_server(
        own.connection(),
        &format!(
            "CREATE USER [{login}] FOR LOGIN [{login}]; \
             GRANT CONNECT TO [{login}]; GRANT SELECT ON SCHEMA::dbo TO [{login}];"
        ),
    );
    let as_login = with_key(
        &with_key(own.connection(), "User Id", &login),
        "Password",
        password,
    );
    let limited = Demo::new("census2794-hidden");
    let pull = limited.run(&["pull", "--db", &as_login]);
    let all = Demo::new("census2794-hidden-admin");
    let admin = all.run(&["pull", "--db", own.connection()]);
    after_test_on_server(&server, &format!("USE master; DROP LOGIN [{login}];"));

    assert_eq!(code(&pull), 0, "{}", said(&pull));
    let seen = sentence("synonym", "dbo.seen_syn");
    let hidden = sentence("synonym", "hid.unseen_syn");
    let notices = pulled_notices(&pull);
    let fact: Vec<&String> = notices
        .iter()
        .filter(|line| line.contains(HIDDEN_NOTICE))
        .collect();
    assert_eq!(fact.len(), 1, "{}", said(&pull));
    assert!(
        fact[0].contains("sequences, synonyms, user-defined table types, security policies, database DDL triggers"),
        "{}",
        fact[0]
    );
    assert!(notices.contains(&seen), "{}", said(&pull));
    assert!(!notices.contains(&hidden), "{}", said(&pull));
    assert_eq!(notices.len(), 2, "{}", said(&pull));

    // Negative: with the grant the same database names both, and no such notice.
    assert_eq!(code(&admin), 0, "{}", said(&admin));
    let notices = pulled_notices(&admin);
    assert_eq!(
        notices,
        {
            let mut both = vec![seen, hidden];
            both.sort();
            both
        },
        "{}",
        said(&admin)
    );
    assert!(
        !stderr(&admin).contains("VIEW DEFINITION"),
        "{}",
        said(&admin)
    );
}
