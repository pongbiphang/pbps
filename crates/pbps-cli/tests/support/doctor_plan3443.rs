//! `doctor --plan` against the account `apply` uses (#3443, DEC-3443.1).
//!
//! The acceptance: one saved plan with a drop, a grant, a retype and a
//! reference-row delete, checked as a narrow login. `doctor --plan` names
//! exactly the rights the login lacks; `apply` as that login fails where the
//! first of them is spent; with every remedy granted, `doctor --plan` is clean
//! and `apply` succeeds. Then the over-demand pins: what a plan does not
//! touch is never asked.

use super::*;

const PASSWORD: &str = "doctor-plan";

/// Roles are the server's, not the database's: dropped by hand.
struct Roles(String, Vec<String>);

impl Drop for Roles {
    fn drop(&mut self) {
        for role in &self.1 {
            let _ = try_on_server(&self.0, &format!("DROP ROLE IF EXISTS {role}"));
        }
    }
}

fn roles(server: &str, slug: &str) -> Roles {
    let pid = std::process::id();
    let names = ["dep", "reader", "other", "helper"].map(|r| format!("pbps_{slug}_{r}_{pid}"));
    for role in &names {
        let _ = try_on_server(server, &format!("DROP ROLE IF EXISTS {role}"));
    }
    Roles(server.to_owned(), names.to_vec())
}

/// `connection` as the login `user`.
fn as_login(connection: &str, user: &str) -> String {
    format!(
        "{} user={user} password={PASSWORD}",
        connection
            .split_whitespace()
            .filter(|word| !word.starts_with("user=") && !word.starts_with("password="))
            .collect::<Vec<_>>()
            .join(" ")
    )
}

/// The `preflight.unchecked` notes of a `doctor --plan` JSON answer.
fn unchecked_notes(json: &str) -> Vec<String> {
    let json: serde_json::Value = serde_json::from_str(json).unwrap();
    json["findings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f["id"] == "preflight.unchecked")
        .map(|f| f["message"].as_str().unwrap().to_owned())
        .collect()
}

/// `doctor --plan` as JSON: the exit code, and each `permission.missing`
/// finding's message.
fn doctor_plan(d: &Demo, login: &str, plan: &std::path::Path) -> (i32, Vec<String>, String) {
    let output = d.run(&[
        "doctor",
        "--db",
        login,
        "--plan",
        plan.to_str().unwrap(),
        "--format",
        "json",
    ]);
    let json: serde_json::Value = serde_json::from_str(&stdout(&output))
        .unwrap_or_else(|e| panic!("{e}: {}{}", stdout(&output), stderr(&output)));
    let missing = json["findings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f["id"] == "permission.missing")
        .map(|f| f["message"].as_str().unwrap().to_owned())
        .collect();
    (code(&output), missing, json.to_string())
}

/// The remedy of the `permission.missing` finding whose message says `want`.
fn remedy_of(json: &str, want: &str) -> String {
    let json: serde_json::Value = serde_json::from_str(json).unwrap();
    let found =
        json["findings"].as_array().unwrap().iter().find(|f| {
            f["id"] == "permission.missing" && f["message"].as_str().unwrap().contains(want)
        });
    let found = found.unwrap_or_else(|| panic!("no finding says {want}: {json}"));
    found["remedy"]
        .as_str()
        .unwrap_or_else(|| panic!("no remedy on {found}"))
        .to_owned()
}

/// A remedy as the operator runs it: the account's placeholder filled in.
fn filled(remedy: &str, account: &str, column: &str) -> String {
    remedy
        .replace("\"<database role>\"", &format!("\"{account}\""))
        .replace("\"<column>\"", &format!("\"{column}\""))
}

pub(super) fn names_what_apply_spends_and_apply_agrees(server: &str) {
    let roles = roles(server, "dp3443");
    let [dep, reader, other, helper] = [&roles.1[0], &roles.1[1], &roles.1[2], &roles.1[3]];
    let own = OwnDatabase::new(server, "doctor-plan3443");
    let connection = own.connection();
    // `app` is another role's, so a drop is the table owner's alone.
    on_server(
        connection,
        &format!(
            "CREATE ROLE {dep} LOGIN PASSWORD '{PASSWORD}'; CREATE ROLE {reader}; CREATE ROLE {other}; \
             CREATE ROLE {helper}; \
             CREATE SCHEMA app AUTHORIZATION {other}; GRANT USAGE, CREATE ON SCHEMA app TO {dep}; \
             GRANT CREATE ON SCHEMA public TO {dep}; GRANT USAGE ON SCHEMA app TO {reader}; \
             CREATE TABLE app.t (id bigint PRIMARY KEY, n integer); \
             CREATE TABLE app.old (id bigint PRIMARY KEY); \
             CREATE TABLE app.g (id bigint PRIMARY KEY); \
             CREATE TABLE app.ref (code text PRIMARY KEY); INSERT INTO app.ref VALUES ('a'), ('b'); \
             CREATE TABLE app.child (id bigint PRIMARY KEY, code text REFERENCES app.ref (code)); \
             INSERT INTO app.child VALUES (1, 'a'); \
             ALTER TABLE app.t OWNER TO {dep}; ALTER TABLE app.old OWNER TO {dep}; \
             ALTER TABLE app.g OWNER TO {other}; ALTER TABLE app.ref OWNER TO {dep}; \
             ALTER TABLE app.child OWNER TO {dep}"
        ),
    );
    let login = as_login(connection, dep);
    let d = Demo::new("doctor-plan3443");
    succeeds(d.run(&["pull", "--db", &login]));
    d.commit();
    succeeds(d.run(&["baseline", "--db", &login, "--reason", "adopt"]));

    // The plan: a retype, a drop, a grant, and a reference-row delete.
    std::fs::write(
        d.dir.join("schema/app.t.yml"),
        "table: app.t\ncolumns:\n  id: {type: bigint, nullable: false}\n  n: {type: bigint}\n\
         primary_key: {name: t_pkey, columns: [id]}\n",
    )
    .unwrap();
    std::fs::remove_file(d.dir.join("schema/app.old.yml")).unwrap();
    succeeds(d.run(&["drop-table", "app.old", "--reason", "retired"]));
    std::fs::write(
        d.dir.join("schema/app.ref.yml"),
        "table: app.ref\ncolumns:\n  code: {type: text, nullable: false}\n\
         primary_key: {name: ref_pkey, columns: [code]}\n\
         data:\n  mode: exact\n  rows:\n    a: {}\n",
    )
    .unwrap();
    std::fs::write(
        d.dir.join(format!("schema/roles/{reader}.yml")),
        format!("role: {reader}\ngrants:\n  schema::app: [usage]\n  app.g: [select]\n"),
    )
    .unwrap();
    succeeds(d.run(&["plan"]));
    d.commit();
    let plan = d.dir.join("plan.json");
    succeeds(d.run(&["plan", "--db", &login, "--out", plan.to_str().unwrap()]));

    // The drop's table becomes another's, and so does the child the delete
    // probe reads; the grant's table was another's all along. The deleted
    // row's table too, its rows read and deleted through a role the login
    // inherits: the delete's guard locks the row `FOR UPDATE`, which needs
    // `UPDATE` on some column.
    on_server(
        connection,
        &format!(
            "ALTER TABLE app.old OWNER TO {other}; ALTER TABLE app.child OWNER TO {other}; \
             ALTER TABLE app.ref OWNER TO {other}; GRANT SELECT, DELETE ON app.ref TO {helper}; \
             GRANT {helper} TO {dep}"
        ),
    );
    let (exit, missing, json) = doctor_plan(&d, &login, &plan);
    assert_eq!(exit, 2, "{json}");
    let expected = [
        "lacks OWNERSHIP (of it or of its schema) on TABLE \"app\".\"old\"",
        "lacks SELECT on TABLE \"app\".\"child\" (\"code\")",
        "lacks SELECT WITH GRANT OPTION on TABLE \"app\".\"g\"",
        "lacks UPDATE on TABLE \"app\".\"ref\" (any one column)",
    ];
    for want in expected {
        assert!(
            missing.iter().any(|m| m.contains(want)),
            "missing {want}: {json}"
        );
    }
    assert_eq!(missing.len(), expected.len(), "exactly these: {json}");
    // Each carries the statement that repairs it, as the engine writes it,
    // and the message says how to run it.
    let remedies = expected.map(|want| remedy_of(&json, want));
    assert_eq!(
        remedies,
        [
            "ALTER TABLE \"app\".\"old\" OWNER TO \"<database role>\";",
            "GRANT SELECT (\"code\") ON TABLE \"app\".\"child\" TO \"<database role>\";",
            "GRANT SELECT ON TABLE \"app\".\"g\" TO \"<database role>\" WITH GRANT OPTION;",
            // No column is named, so no statement is: an instruction.
            "have the owner of TABLE \"app\".\"ref\" (any one column), or a role that may grant it, \
             grant the account UPDATE on it",
        ],
        "{json}"
    );
    // A statement's message says how to fill the account in; an instruction
    // names no account to fill in.
    assert_eq!(
        missing
            .iter()
            .filter(|m| m.contains("quotes included"))
            .count(),
        3,
        "{json}"
    );
    // The delete's probe finds the child in the catalog when it runs, which
    // no `EXPLAIN` sees: a note. The guard inside the delete's statement
    // reads the child too, and that read is the demand above.
    let notes = unchecked_notes(&json);
    assert!(
        notes
            .iter()
            .any(|n| n.contains("still reference") && n.contains("catalog at run time")),
        "{json}"
    );

    // `apply` as the login fails on the first of them it reaches: the delete
    // probe reads the child before any statement runs.
    let checksum = plan_checksum(&plan);
    let apply = || {
        d.run(&[
            "apply",
            "--db",
            &login,
            "--plan",
            plan.to_str().unwrap(),
            "--checksum",
            &checksum,
            "--allow",
            "destructive,data-delete,grant-widen",
        ])
    };
    let refused = apply();
    assert_ne!(
        code(&refused),
        0,
        "{}{}",
        stdout(&refused),
        stderr(&refused)
    );
    let said = format!("{}{}", stdout(&refused), stderr(&refused));
    assert!(said.contains("permission denied for table child"), "{said}");

    // Every printed remedy run, as the operator would: nothing is missing,
    // and the plan applies. The login is itself a declared role here (`pull`
    // found its schema grants), and `apply` refuses a column grant or a
    // grant option on a declared role; so the privileges are granted to a
    // role it inherits, and ownership to the login.
    // The instruction is read, not run: the operator grants `UPDATE` on the
    // table, which is what it says.
    on_server(connection, &format!("GRANT UPDATE ON app.ref TO {helper}"));
    for remedy in remedies.iter().filter(|r| !r.starts_with("have ")) {
        let account = if remedy.starts_with("ALTER") {
            dep
        } else {
            helper
        };
        on_server(connection, &filled(remedy, account, "code"));
    }
    let (exit, missing, json) = doctor_plan(&d, &login, &plan);
    assert_eq!((exit, missing.len()), (0, 0), "{json}");
    let applied = apply();
    assert_eq!(
        code(&applied),
        0,
        "{}{}",
        stdout(&applied),
        stderr(&applied)
    );
    // The database first: a role that owns objects in it cannot be dropped.
    drop(own);
    drop(roles);
}

/// What a plan does not spend is not asked (report §8.4): a plan that only
/// adds a column to `app.t` needs no `CREATE` on `app`, no ownership of the
/// tables it leaves alone, no `REFERENCES` on an undeclared key's target and
/// no grant option for a grant that does not change.
pub(super) fn asks_nothing_the_plan_does_not_spend(server: &str) {
    let roles = roles(server, "do3443");
    let [dep, reader, other] = [&roles.1[0], &roles.1[1], &roles.1[2]];
    let own = OwnDatabase::new(server, "doctor-over3443");
    let connection = own.connection();
    on_server(
        connection,
        &format!(
            "CREATE ROLE {dep} LOGIN PASSWORD '{PASSWORD}'; CREATE ROLE {reader}; CREATE ROLE {other}; \
             CREATE SCHEMA app AUTHORIZATION {other}; GRANT USAGE ON SCHEMA app TO {dep}; \
             CREATE SCHEMA shared AUTHORIZATION {other}; GRANT USAGE ON SCHEMA shared TO {dep}; \
             GRANT CREATE ON SCHEMA public TO {dep}; \
             CREATE TABLE shared.p (id bigint PRIMARY KEY); \
             CREATE TABLE app.t (id bigint PRIMARY KEY); ALTER TABLE app.t OWNER TO {dep}; \
             CREATE TABLE app.u (id bigint PRIMARY KEY); ALTER TABLE app.u OWNER TO {other}; \
             GRANT USAGE ON SCHEMA app TO {reader}; GRANT SELECT ON app.u TO {reader}; \
             CREATE TABLE app.c (id bigint PRIMARY KEY, pid bigint REFERENCES shared.p (id)); \
             ALTER TABLE app.c OWNER TO {other}"
        ),
    );
    let login = as_login(connection, dep);
    let d = Demo::new("doctor-over3443");
    succeeds(d.run(&["pull", "--db", &login]));
    std::fs::write(
        d.dir.join(format!("schema/roles/{reader}.yml")),
        format!("role: {reader}\ngrants:\n  schema::app: [usage]\n  app.u: [select]\n"),
    )
    .unwrap();
    d.commit();
    succeeds(d.run(&["baseline", "--db", &login, "--reason", "adopt"]));
    std::fs::write(
        d.dir.join("schema/app.t.yml"),
        "table: app.t\ncolumns:\n  id: {type: bigint, nullable: false}\n  note: {type: text}\n\
         primary_key: {name: t_pkey, columns: [id]}\n",
    )
    .unwrap();
    succeeds(d.run(&["plan"]));
    d.commit();
    let plan = d.dir.join("plan.json");
    succeeds(d.run(&["plan", "--db", &login, "--out", plan.to_str().unwrap()]));
    let (exit, missing, json) = doctor_plan(&d, &login, &plan);
    assert_eq!((exit, missing.len()), (0, 0), "{json}");
    for unasked in [
        "CREATE on SCHEMA",
        "\"app\".\"u\"",
        "\"app\".\"c\"",
        "REFERENCES",
        "GRANT OPTION",
    ] {
        assert!(!json.contains(unasked), "{unasked} is not spent: {json}");
    }
    // Negative: the one right it does spend is asked.
    on_server(connection, &format!("ALTER TABLE app.t OWNER TO {other}"));
    let (exit, missing, json) = doctor_plan(&d, &login, &plan);
    assert_eq!(exit, 2, "{json}");
    assert!(
        missing
            .iter()
            .any(|m| m.contains("lacks OWNERSHIP on TABLE \"app\".\"t\"")),
        "{json}"
    );
    // The database first: a role that owns objects in it cannot be dropped.
    drop(own);
    drop(roles);
}

/// Apply's own pre-flight probes are explained as the login, never run
/// (DEC-3443.1): adding a `NOT NULL` column with no default counts the
/// table's rows first, and an owner that revoked its own `SELECT` cannot.
/// Holding it, `doctor --plan` is clean even though the row it would count
/// is there: `EXPLAIN` reads no row, and only `apply` judges the data.
pub(super) fn explains_apply_s_own_probes(server: &str) {
    let roles = roles(server, "dx3443");
    let [dep, other] = [&roles.1[0], &roles.1[2]];
    let own = OwnDatabase::new(server, "doctor-probe3443");
    let connection = own.connection();
    on_server(
        connection,
        &format!(
            "CREATE ROLE {dep} LOGIN PASSWORD '{PASSWORD}'; CREATE ROLE {other}; \
             CREATE SCHEMA app AUTHORIZATION {other}; GRANT USAGE ON SCHEMA app TO {dep}; \
             GRANT CREATE ON SCHEMA public TO {dep}; \
             CREATE TABLE app.t (id bigint PRIMARY KEY); INSERT INTO app.t VALUES (1); \
             ALTER TABLE app.t OWNER TO {dep}"
        ),
    );
    let login = as_login(connection, dep);
    let d = Demo::new("doctor-probe3443");
    succeeds(d.run(&["pull", "--db", &login]));
    d.commit();
    succeeds(d.run(&["baseline", "--db", &login, "--reason", "adopt"]));
    std::fs::write(
        d.dir.join("schema/app.t.yml"),
        "table: app.t\ncolumns:\n  id: {type: bigint, nullable: false}\n  \
         k: {type: integer, nullable: false}\nprimary_key: {name: t_pkey, columns: [id]}\n",
    )
    .unwrap();
    succeeds(d.run(&["plan"]));
    d.commit();
    let plan = d.dir.join("plan.json");
    succeeds(d.run(&["plan", "--db", &login, "--out", plan.to_str().unwrap()]));

    on_server(connection, &format!("REVOKE SELECT ON app.t FROM {dep}"));
    let (exit, missing, json) = doctor_plan(&d, &login, &plan);
    assert_eq!((exit, missing.len()), (2, 1), "{json}");
    assert!(missing[0].contains("SQLSTATE 42501"), "{json}");
    assert!(missing[0].contains("app.t"), "{json}");

    // Held: clean, though the probe has a row to count.
    on_server(connection, &format!("GRANT SELECT ON app.t TO {dep}"));
    let (exit, missing, json) = doctor_plan(&d, &login, &plan);
    assert_eq!((exit, missing.len()), (0, 0), "{json}");
    assert!(!json.contains("preflight."), "{json}");
    // Negative: apply runs the same probe, and it counts the row.
    let checksum = plan_checksum(&plan);
    let refused = d.run(&[
        "apply",
        "--db",
        &login,
        "--plan",
        plan.to_str().unwrap(),
        "--checksum",
        &checksum,
        "--allow",
        "not-null",
    ]);
    let said = format!("{}{}", stdout(&refused), stderr(&refused));
    assert_ne!(code(&refused), 0, "{said}");
    assert!(
        said.contains("the data will not accept this plan"),
        "{said}"
    );

    // Under row security the read is never explained: planning it could run
    // the policy's function, which here raises (DEC-1172.3). The guard is
    // asked, and the probe is unchecked, as apply leaves it.
    on_server(
        connection,
        "CREATE FUNCTION app.boom() RETURNS boolean IMMUTABLE LANGUAGE plpgsql \
         AS $$ BEGIN RAISE EXCEPTION 'the policy function ran'; END $$; \
         ALTER TABLE app.t ENABLE ROW LEVEL SECURITY; ALTER TABLE app.t FORCE ROW LEVEL SECURITY; \
         CREATE POLICY p ON app.t USING (app.boom())",
    );
    let (exit, missing, json) = doctor_plan(&d, &login, &plan);
    assert_eq!((exit, missing.len()), (0, 0), "{json}");
    let notes = unchecked_notes(&json);
    assert!(
        notes.iter().any(|n| n.contains("row security is in force")),
        "{json}"
    );
    assert!(!json.contains("P0001"), "{json}");
    drop(own);
    drop(roles);
}

/// How many `permission.missing` findings say `want`.
fn count(missing: &[String], want: &str) -> usize {
    missing.iter().filter(|m| m.contains(want)).count()
}

/// A membership the login does not inherit passes none of the group's
/// privileges to it, so a grant to that group earlier in the plan changes
/// nothing the login spends: the gap stays a gap (DEC-3443.1). A group it
/// does inherit may have changed it, and the answer is unverified.
pub(super) fn a_group_the_login_does_not_inherit_hides_no_gap(server: &str) {
    let roles = roles(server, "dg3443");
    let [dep, group, other] = [&roles.1[0], &roles.1[1], &roles.1[2]];
    let own = OwnDatabase::new(server, "doctor-group3443");
    let connection = own.connection();
    on_server(
        connection,
        &format!(
            "CREATE ROLE {dep} LOGIN PASSWORD '{PASSWORD}'; CREATE ROLE {group}; \
             CREATE ROLE {other}; CREATE SCHEMA app AUTHORIZATION {other}; \
             GRANT USAGE ON SCHEMA app TO {dep}, {group}; \
             GRANT CREATE ON SCHEMA public TO {dep}; \
             CREATE TABLE app.g (id bigint PRIMARY KEY); ALTER TABLE app.g OWNER TO {other}; \
             GRANT SELECT, INSERT ON app.g TO {dep}"
        ),
    );
    let login = as_login(connection, dep);
    let d = Demo::new("doctor-group3443");
    succeeds(d.run(&["pull", "--db", &login]));
    d.commit();
    succeeds(d.run(&["baseline", "--db", &login, "--reason", "adopt"]));
    // A grant of `SELECT` to the group, then the read-back of the table's
    // rows, which spends `SELECT` on it: the grant may change that answer
    // where the login belongs to the group.
    std::fs::write(
        d.dir.join("schema/app.g.yml"),
        "table: app.g\ncolumns:\n  id: {type: bigint, nullable: false}\n\
         primary_key: {name: g_pkey, columns: [id]}\n\
         data:\n  mode: exact\n  rows:\n    1: {}\n",
    )
    .unwrap();
    std::fs::write(
        d.dir.join(format!("schema/roles/{group}.yml")),
        format!("role: {group}\ngrants:\n  schema::app: [usage]\n  app.g: [select]\n"),
    )
    .unwrap();
    succeeds(d.run(&["plan"]));
    d.commit();
    let plan = d.dir.join("plan.json");
    succeeds(d.run(&["plan", "--db", &login, "--out", plan.to_str().unwrap()]));
    // Planning read the rows back; the saved plan is checked without that.
    on_server(connection, &format!("REVOKE SELECT ON app.g FROM {dep}"));
    let read = "lacks SELECT on TABLE \"app\".\"g\" — reading the declared rows back";

    let member = |inherit: &str| {
        on_server(
            connection,
            &format!("REVOKE {group} FROM {dep}; GRANT {group} TO {dep} WITH INHERIT {inherit}"),
        );
    };
    // Not inherited: the group's grant is nothing the login holds, so the
    // read-back is missing, as it is with no grant at all.
    member("FALSE");
    let (exit, missing, json) = doctor_plan(&d, &login, &plan);
    assert_eq!((exit, count(&missing, read)), (2, 1), "{json}");
    assert!(!json.contains("permission.unverified"), "{json}");
    // Negative: inherited, the grant may have given it, so it is unverified.
    member("TRUE");
    let (exit, missing, json) = doctor_plan(&d, &login, &plan);
    assert_eq!((exit, count(&missing, read)), (2, 0), "{json}");
    assert!(json.contains("permission.unverified"), "{json}");
    drop(own);
    drop(roles);
}

/// A column's owned sequence is found by its OID, so a login without `USAGE`
/// on the table's schema still gets every answer of the plan: the missing
/// `USAGE` among them, and the exit is 2, not the 1 of a failed question.
pub(super) fn an_unreadable_sequence_schema_loses_no_answer(server: &str) {
    let roles = roles(server, "ds3443");
    let [dep, reader, other] = [&roles.1[0], &roles.1[1], &roles.1[2]];
    let own = OwnDatabase::new(server, "doctor-seq3443");
    let connection = own.connection();
    on_server(
        connection,
        &format!(
            "CREATE ROLE {dep} LOGIN PASSWORD '{PASSWORD}'; CREATE ROLE {reader}; \
             CREATE ROLE {other}; CREATE SCHEMA app AUTHORIZATION {other}; \
             GRANT USAGE ON SCHEMA app TO {dep}, {reader}; \
             GRANT CREATE ON SCHEMA public TO {dep}; \
             CREATE TABLE app.t (id serial PRIMARY KEY); ALTER TABLE app.t OWNER TO {other}; \
             CREATE TABLE app.g (id bigint PRIMARY KEY); ALTER TABLE app.g OWNER TO {other}"
        ),
    );
    let login = as_login(connection, dep);
    let d = Demo::new("doctor-seq3443");
    succeeds(d.run(&["pull", "--db", &login]));
    d.commit();
    succeeds(d.run(&["baseline", "--db", &login, "--reason", "adopt"]));
    std::fs::write(
        d.dir.join(format!("schema/roles/{reader}.yml")),
        format!(
            "role: {reader}\ngrants:\n  schema::app: [usage]\n  sequence::app.t.id: [usage]\n  \
             app.g: [select]\n"
        ),
    )
    .unwrap();
    succeeds(d.run(&["plan"]));
    d.commit();
    let plan = d.dir.join("plan.json");
    succeeds(d.run(&["plan", "--db", &login, "--out", plan.to_str().unwrap()]));
    let usage = "lacks USAGE on SCHEMA \"app\"";
    let grant = "lacks SELECT WITH GRANT OPTION on TABLE \"app\".\"g\"";
    let sequence = "lacks USAGE WITH GRANT OPTION on SEQUENCE";

    // With the schema readable, the other two gaps are the whole answer.
    let (exit, missing, json) = doctor_plan(&d, &login, &plan);
    assert_eq!(exit, 2, "{json}");
    assert_eq!(count(&missing, usage), 0, "{json}");
    assert!(
        count(&missing, grant) > 0 && count(&missing, sequence) > 0,
        "{json}"
    );
    // Without it, name resolution of the sequence would raise: every answer
    // stays, and the schema is a gap of its own.
    on_server(
        connection,
        &format!("REVOKE USAGE ON SCHEMA app FROM {dep}"),
    );
    let (exit, missing, json) = doctor_plan(&d, &login, &plan);
    assert_eq!(exit, 2, "{json}");
    assert!(!json.contains("permission.unknown"), "{json}");
    assert!(count(&missing, usage) > 0, "{json}");
    assert!(count(&missing, grant) > 0, "{json}");
    // The schema's `USAGE` has its own statement, and running it as the
    // owner of the schema's objects makes the plan answerable again.
    let remedy = remedy_of(&json, usage);
    assert_eq!(
        remedy,
        "GRANT USAGE ON SCHEMA \"app\" TO \"<database role>\";"
    );
    on_server(connection, &filled(&remedy, dep, "id"));
    let (_, missing, json) = doctor_plan(&d, &login, &plan);
    assert_eq!(count(&missing, usage), 0, "{json}");
    drop(own);
    drop(roles);
}

/// A retune that renames an owned sequence is guarded by the sequence's name
/// as the catalog holds it, found by OID: a login without `USAGE` on the
/// table's schema still gets every answer, the missing `USAGE` among them,
/// and the exit is 2, not the 1 of a failed question (round 9 F3, #3443).
pub(super) fn a_guarded_sequence_rename_loses_no_answer_without_schema_usage(server: &str) {
    let roles = roles(server, "dg3443");
    let [dep, other] = [&roles.1[0], &roles.1[2]];
    let own = OwnDatabase::new(server, "doctor-guard3443");
    let connection = own.connection();
    on_server(connection, "CREATE SCHEMA app");
    let d = Demo::new("doctor-guard3443");
    let table = |name: &str| {
        format!(
            "table: app.t\ncolumns:\n  id: {{type: serial, sequence: {{name: {name}}}}}\n\
             primary_key: {{name: t_pkey, columns: [id]}}\n"
        )
    };
    d.table(&table("s"));
    succeeds(d.run(&["plan"]));
    d.commit();
    succeeds(d.run(&["baseline", "--db", connection, "--reason", "empty database"]));
    let plan = d.dir.join("plan.json");
    succeeds(d.run(&["plan", "--db", connection, "--out", plan.to_str().unwrap()]));
    succeeds(approved_apply(&d, connection, &plan, &[]));
    // The declaration now names another sequence: a retune that renames it.
    d.table(&table("s2"));
    succeeds(d.run(&["plan"]));
    d.commit();
    succeeds(d.run(&["plan", "--db", connection, "--out", plan.to_str().unwrap()]));
    on_server(
        connection,
        &format!(
            "CREATE ROLE {dep} LOGIN PASSWORD '{PASSWORD}'; CREATE ROLE {other}; \
             ALTER SCHEMA app OWNER TO {other}; ALTER TABLE app.t OWNER TO {other}; \
             GRANT CREATE ON SCHEMA public TO {dep}"
        ),
    );
    let login = as_login(connection, dep);
    let usage = "lacks USAGE on SCHEMA \"app\"";
    let (exit, missing, json) = doctor_plan(&d, &login, &plan);
    assert_eq!(exit, 2, "{json}");
    assert!(!json.contains("permission.unknown"), "{json}");
    // By name, the sequence's lookup raises without `USAGE` on its schema
    // and discards every answer; by OID the missing `USAGE` is reported.
    assert!(count(&missing, usage) > 0, "{json}");
    on_server(connection, &format!("GRANT USAGE ON SCHEMA app TO {dep}"));
    let (_, missing, json) = doctor_plan(&d, &login, &plan);
    assert_eq!(count(&missing, usage), 0, "{json}");
    drop(own);
    drop(roles);
}
