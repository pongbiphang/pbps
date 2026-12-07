//! Live acceptance of #2563 slice 3: a domain check that calls a routine the
//! plan rebuilds is taken off before the routine's drop and put back after its
//! create, so the rows the new routine judges are checked again.
//!
//! PostgreSQL refuses `DROP FUNCTION` while a domain's check calls it
//! (measured, `modules.rs`). Before this slice the reader reported the check
//! as unrepresentable and the plan was refused.
use super::*;

/// A domain whose check calls `app.ok(text)`, a table of it, and two rows the
/// current rule accepts. Adopted, so the domain and the function are declared.
fn adopted_domain(name: &str) -> (OwnDatabase, Demo) {
    let own = OwnDatabase::new(&server(), name);
    on_server(
        own.connection(),
        "CREATE SCHEMA app; \
         CREATE FUNCTION app.ok(t text) RETURNS boolean LANGUAGE sql IMMUTABLE \
           SET search_path = pg_catalog AS $$ SELECT length(t) > 0 $$; \
         CREATE DOMAIN app.label AS text CONSTRAINT label_check CHECK (app.ok(VALUE)); \
         CREATE TABLE app.t (id integer PRIMARY KEY, v app.label); \
         INSERT INTO app.t VALUES (1, 'abc'), (2, 'hello')",
    );
    let d = Demo::new(name);
    succeeds(d.run(&["pull", "--db", own.connection()]));
    d.commit();
    succeeds(d.run(&["baseline", "--db", own.connection(), "--reason", "adopt"]));
    (own, d)
}

/// Rewrites the rule `app.ok` applies.
fn change_rule(d: &Demo, to: &str) {
    let function = d.dir.join("schema/app.ok%28text%29.function.yml");
    let text = std::fs::read_to_string(&function).unwrap();
    let edited = text.replace("length(t) > 0", to);
    assert_ne!(edited, text, "the pulled body:\n{text}");
    std::fs::write(&function, edited).unwrap();
}

fn label_check_validated(connection: &str) -> i64 {
    scalar(
        connection,
        "SELECT count(*) FROM pg_catalog.pg_constraint \
          WHERE conname = 'label_check' AND contypid = 'app.label'::regtype AND convalidated",
    )
}

#[test]
#[ignore = "needs a live PostgreSQL; set PBPS_TEST_PG_DB"]
fn a_domain_check_calling_a_rebuilt_function_is_put_back_and_validated() {
    let (own, d) = adopted_domain("domain-check-rebuilt-function");
    let connection = own.connection();
    change_rule(&d, "length(t) > 1");
    let (plan, script) = connected_plan(&d, connection);
    let at = |needle: &str| {
        script
            .find(needle)
            .unwrap_or_else(|| panic!("`{needle}` missing from:\n{script}"))
    };
    let taken_off = at("DROP CONSTRAINT \"label_check\"");
    let dropped = at("DROP FUNCTION \"app\".\"ok\"");
    let created = at("CREATE FUNCTION \"app\".\"ok\"");
    let put_back = at("ADD CONSTRAINT \"label_check\"");
    let validated = at("VALIDATE CONSTRAINT \"label_check\"");
    assert!(taken_off < dropped, "{script}");
    assert!(dropped < created, "{script}");
    assert!(created < put_back, "{script}");
    assert!(put_back < validated, "{script}");
    assert!(
        script[put_back..validated].contains("NOT VALID"),
        "the check is added unvalidated, then validated: {script}"
    );
    // Putting the check back validates stored rows against the new routine,
    // a constraint risk the plan states and the gate holds until approved.
    let unapproved = approved_apply(&d, connection, &plan, &[]);
    assert!(!unapproved.status.success());
    assert!(
        stderr(&unapproved).contains("constraint"),
        "{}",
        stderr(&unapproved)
    );
    succeeds(approved_apply(
        &d,
        connection,
        &plan,
        &["--allow", "constraint"],
    ));
    assert_eq!(label_check_validated(connection), 1);
    succeeds(d.run(&["verify", "--db", connection]));
    let next = succeeds(d.run(&["plan", "--db", connection]));
    assert!(stdout(&next).contains("No changes"), "{}", stdout(&next));
}

/// The negative case: the new rule rejects a row that is already stored, so
/// validating the put-back check fails, and the whole plan rolls back.
#[test]
#[ignore = "needs a live PostgreSQL; set PBPS_TEST_PG_DB"]
fn a_rebuilt_function_that_rejects_a_stored_row_fails_at_validation_and_rolls_back() {
    let (own, d) = adopted_domain("domain-check-rejects-row");
    let connection = own.connection();
    change_rule(&d, "length(t) > 3");
    let (plan, _) = connected_plan(&d, connection);
    let out = approved_apply(&d, connection, &plan, &["--allow", "constraint"]);
    assert!(!out.status.success(), "{}", stdout(&out));
    // The engine names the column whose stored value the new rule rejects.
    assert!(
        stderr(&out).contains("column \"v\" of table \"t\" contains values that violate"),
        "{}",
        stderr(&out)
    );
    assert_eq!(label_check_validated(connection), 1, "the old check stands");
    assert_eq!(
        scalar(
            connection,
            "SELECT count(*) FROM pg_catalog.pg_proc \
              WHERE oid = 'app.ok(text)'::regprocedure AND prosrc LIKE '%length(t) > 0%'"
        ),
        1,
        "the old rule stands"
    );
}
