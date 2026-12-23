//! A recording of a database that lacks an annotated object records no edge to
//! it (#3341), against a live PostgreSQL.
//!
//! `baseline` once recorded every declared `depends_on:` edge beside a snapshot
//! that had left out the objects the database lacks, and every later `plan` was
//! refused with "unknown dependency owner". The offline cases (`flow_sqlite`)
//! show the recorded set; these show the plan, the apply and the second plan on
//! the engine: the next plan creates both objects, and nothing is left to plan.
use super::{Demo, OwnDatabase, code, on_server, plan_checksum, stderr, stdout};
use crate::cli_helpers::plan_no_dev_and_commit;
use std::process::Output;

fn ok(o: Output) -> Output {
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    o
}

/// A table that waits for a function, a domain whose check waits for another.
const FILES: [(&str, &str); 4] = [
    (
        "app.a.yml",
        "function: app.a()\ndefinition: |-\n  () RETURNS integer LANGUAGE sql AS $$ SELECT 1 $$\n",
    ),
    (
        "app.positive.yml",
        "function: app.positive(integer)\ndefinition: |-\n  (x integer) RETURNS boolean LANGUAGE sql IMMUTABLE AS $$ SELECT x > 0 $$\n",
    ),
    (
        "app.pos.yml",
        "domain: app.pos\ndepends_on:\n  \"check::type::app.pos.pos_ck\": [\"module::app.positive(integer)\"]\n\
         type: int\nchecks:\n  pos_ck: \"VALUE > 0\"\n",
    ),
    (
        "app.t.yml",
        "table: app.t\ndepends_on: [\"module::app.a()\"]\ncolumns:\n  id: {type: int, nullable: false}\n",
    ),
];

fn project(server: &str, slug: &str) -> (Demo, OwnDatabase) {
    let own = OwnDatabase::new(server, slug);
    on_server(own.connection(), "CREATE SCHEMA app");
    let d = Demo::new(slug);
    for (name, body) in FILES {
        std::fs::write(d.dir.join("schema").join(name), body).unwrap();
    }
    // The identities of the declarations, which a recorded edge binds to.
    plan_no_dev_and_commit(&d);
    (d, own)
}

/// The edges the ledger's newest entry records.
fn recorded(own: &OwnDatabase) -> i64 {
    super::scalar(
        own.connection(),
        "SELECT jsonb_array_length((state_json::jsonb)->'object_deps') \
         FROM public.__pbps_state ORDER BY id DESC LIMIT 1",
    )
}

/// The database holds neither object: the recording names no edge, the next
/// plan creates both, and after the apply the second plan is `No changes.`
pub fn a_baseline_of_a_database_without_the_objects_records_no_edge_to_them(server: &str) {
    let (d, own) = project(server, "edges-3341-empty");
    let connection = own.connection();
    ok(d.run(&["baseline", "--db", connection, "--reason", "empty database"]));
    assert_eq!(recorded(&own), 0);
    let plan = d.dir.join("plan.json");
    let planned = ok(d.run(&["plan", "--db", connection, "--out", plan.to_str().unwrap()]));
    for object in ["app.a()", "app.pos", "app.t"] {
        assert!(stdout(&planned).contains(object), "{}", stdout(&planned));
    }
    ok(d.run(&[
        "apply",
        "--db",
        connection,
        "--plan",
        plan.to_str().unwrap(),
        "--checksum",
        &plan_checksum(&plan),
        "--allow",
        "constraint,narrowing",
    ]));
    let next = ok(d.run(&["plan", "--db", connection]));
    assert!(stdout(&next).contains("No changes"), "{}", stdout(&next));
    ok(d.run(&["verify", "--db", connection]));
    assert_eq!(recorded(&own), 2, "the apply records both declared edges");
}

/// Negative: the database holds both, so the recording keeps every edge and the
/// next plan is `No changes.`
pub fn a_baseline_of_a_database_holding_the_objects_still_records_the_edges(server: &str) {
    let (d, own) = project(server, "edges-3341-held");
    let connection = own.connection();
    // Built by the project itself, so what the database holds is what is declared.
    ok(d.run(&["bootstrap", "--db", connection]));
    ok(d.run(&["baseline", "--db", connection, "--reason", "as it stands"]));
    assert_eq!(recorded(&own), 2);
    let next = ok(d.run(&["plan", "--db", connection]));
    assert!(stdout(&next).contains("No changes"), "{}", stdout(&next));
}
