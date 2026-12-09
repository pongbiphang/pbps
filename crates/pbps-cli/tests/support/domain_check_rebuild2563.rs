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
    // The cost estimate holds no row for a domain's scan, so the plan's line
    // says so rather than pointing at it (#3383 review).
    let shown = stdout(&succeeds(d.run(&["plan", "--db", connection])));
    assert!(
        shown.contains("that scan is not in the cost estimate"),
        "{shown}"
    );
    assert!(!shown.contains("(see the cost estimate)"), "{shown}");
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

/// A table check that calls the rebuilt routine is put back by one
/// `ADD CONSTRAINT ... CHECK` in a transactional plan, which keeps the plan
/// atomic. The connected plan states what that costs: the table is held
/// `ACCESS EXCLUSIVE` while every row is read, and how many rows there are
/// (or that the table was never analyzed, which is not the same as empty).
#[test]
#[ignore = "needs a live PostgreSQL; set PBPS_TEST_PG_DB"]
fn a_put_back_table_check_states_its_lock_and_its_rows() {
    let name = "table-check-put-back-cost";
    let own = OwnDatabase::new(&server(), name);
    let connection = own.connection();
    on_server(
        connection,
        "CREATE SCHEMA app; \
         CREATE FUNCTION app.ok(t text) RETURNS boolean LANGUAGE sql IMMUTABLE \
           SET search_path = pg_catalog AS $$ SELECT length(t) > 0 $$; \
         CREATE TABLE app.t (id integer PRIMARY KEY, v text CONSTRAINT v_ok CHECK (app.ok(v))); \
         INSERT INTO app.t VALUES (1, 'abc'), (2, 'hello')",
    );
    let d = Demo::new(name);
    succeeds(d.run(&["pull", "--db", connection]));
    d.commit();
    succeeds(d.run(&["baseline", "--db", connection, "--reason", "adopt"]));
    change_rule(&d, "length(t) > 1");
    succeeds(d.run(&["plan"]));
    d.commit();
    let put_back_cost = |analyzed: bool| {
        let artifact = d.dir.join(format!("plan-{analyzed}.json"));
        let out = succeeds(d.run(&[
            "plan",
            "--db",
            connection,
            "--format",
            "json",
            "--out",
            artifact.to_str().unwrap(),
        ]));
        let report: serde_json::Value = serde_json::from_str(&stdout(&out)).unwrap();
        let saved: pbps_model::SavedPlan =
            serde_json::from_str(&std::fs::read_to_string(&artifact).unwrap()).unwrap();
        let at = saved
            .changes
            .changes
            .iter()
            .position(|p| {
                matches!(&p.change, pbps_model::Change::Constraint(
                    pbps_model::ConstraintChange::AddCheck { name, .. }) if name.raw() == "v_ok")
            })
            .expect("the check is put back");
        let created = saved
            .changes
            .changes
            .iter()
            .rposition(|p| matches!(&p.change, pbps_model::Change::Module(_)))
            .expect("the routine is rebuilt");
        assert!(created < at, "put back after the create");
        report["data"]["cost"]["changes"][at].clone()
    };
    let never = put_back_cost(false);
    assert_eq!(never["lock"], "AccessExclusiveLock", "{never}");
    assert_eq!(never["blocks"], "reads and writes", "{never}");
    assert_eq!(never["reads"]["value"], "every_row", "{never}");
    // Negative: a table nobody analyzed is not reported as holding no rows.
    assert_eq!(never["rows"]["status"], "never_analyzed", "{never}");
    on_server(connection, "ANALYZE app.t");
    let analyzed = put_back_cost(true);
    assert_eq!(analyzed["rows"]["status"], "estimated", "{analyzed}");
    assert_eq!(analyzed["rows"]["count"], 2, "{analyzed}");
    // The human plan names the one way to keep the lock brief (DEC-2563.11).
    let shown = stdout(&succeeds(d.run(&["plan", "--db", connection])));
    assert!(
        shown.contains("`revalidate: skip` on `app.ok(text)` would add it NOT VALID"),
        "{shown}"
    );
}

/// A table check left `NOT VALID` (by `revalidate: skip`, or a person's own
/// `ADD ... NOT VALID`) is a fact
/// about the rows already there. It is carried, as a domain's is (DECISIONS
/// 251, DEC-1635.8): the check compares equal to its declaration, plans and
/// verification go on, and each says how to validate it. Before #2563 slice 3
/// it was refused as unrepresentable, which left the project with no plan.
#[test]
#[ignore = "needs a live PostgreSQL; set PBPS_TEST_PG_DB"]
fn a_not_valid_table_check_is_carried_with_its_remedy() {
    let name = "table-check-not-valid";
    let own = OwnDatabase::new(&server(), name);
    let c = own.connection();
    on_server(
        c,
        "CREATE SCHEMA app; \
         CREATE TABLE app.t (id integer PRIMARY KEY, v text CONSTRAINT v_ok CHECK (length(v) > 0)); \
         INSERT INTO app.t VALUES (1, 'abc')",
    );
    let d = Demo::new(name);
    succeeds(d.run(&["pull", "--db", c]));
    d.commit();
    succeeds(d.run(&["baseline", "--db", c, "--reason", "adopt"]));
    let remedy = r#"ALTER TABLE "app"."t" VALIDATE CONSTRAINT "v_ok";"#;
    // Negative: a validated check says nothing of validation.
    let validated = succeeds(d.run(&["plan", "--db", c]));
    assert!(
        !stderr(&validated).contains("NOT VALID"),
        "{}",
        stderr(&validated)
    );
    on_server(
        c,
        "ALTER TABLE app.t DROP CONSTRAINT v_ok; \
         ALTER TABLE app.t ADD CONSTRAINT v_ok CHECK (length(v) > 0) NOT VALID",
    );
    let plan = succeeds(d.run(&["plan", "--db", c]));
    assert!(stdout(&plan).contains("No changes"), "{}", stdout(&plan));
    assert!(stderr(&plan).contains(remedy), "{}", stderr(&plan));
    let verify = succeeds(d.run(&["verify", "--db", c]));
    assert!(stdout(&verify).contains("No drift"), "{}", stdout(&verify));
    assert!(stderr(&verify).contains(remedy), "{}", stderr(&verify));
    // Running the remedy ends the warning.
    on_server(c, remedy);
    let after = succeeds(d.run(&["plan", "--db", c]));
    assert!(!stderr(&after).contains("NOT VALID"), "{}", stderr(&after));
}

/// The remedy is SQL for a person to copy, but it is still printed text: a
/// check whose name holds a line break must not break the warning's line
/// (#3383 review). The quoted name is escaped like any name in a message.
#[test]
#[ignore = "needs a live PostgreSQL; set PBPS_TEST_PG_DB"]
fn a_not_valid_check_with_a_line_break_in_its_name_is_shown_inertly() {
    let own = OwnDatabase::new(&server(), "not-valid-line-break");
    let c = own.connection();
    on_server(
        c,
        "CREATE SCHEMA app; \
         CREATE TABLE app.t (id integer PRIMARY KEY, v text); \
         ALTER TABLE app.t ADD CONSTRAINT \"v\nfake: line\" CHECK (length(v) > 0) NOT VALID",
    );
    let d = Demo::new("not-valid-line-break");
    let pulled = succeeds(d.run(&["pull", "--db", c]));
    let err = stderr(&pulled);
    let remedy = r#"ALTER TABLE "app"."t" VALIDATE CONSTRAINT U&"v\000Afake: line";"#;
    assert!(err.contains(remedy), "{err}");
    assert!(!err.lines().any(|l| l.starts_with("fake: line")), "{err}");
    // And it runs as printed: the remedy validates that very check (#3383
    // review).
    on_server(c, remedy);
    assert_eq!(validated(c, "v\nfake: line"), 1);
}

/// A table check and a domain check that both call `app.ok(text)`, adopted,
/// with two rows the current rule accepts.
fn adopted_checks(name: &str) -> (OwnDatabase, Demo) {
    let own = OwnDatabase::new(&server(), name);
    on_server(
        own.connection(),
        "CREATE SCHEMA app; \
         CREATE FUNCTION app.ok(t text) RETURNS boolean LANGUAGE sql IMMUTABLE \
           SET search_path = pg_catalog AS $$ SELECT length(t) > 0 $$; \
         CREATE DOMAIN app.label AS text CONSTRAINT label_check CHECK (app.ok(VALUE)); \
         CREATE TABLE app.t (id integer PRIMARY KEY, \
           v text CONSTRAINT v_ok CHECK (app.ok(v)), w app.label); \
         INSERT INTO app.t VALUES (1, 'abc', 'abc'), (2, 'hello', 'hello')",
    );
    let d = Demo::new(name);
    succeeds(d.run(&["pull", "--db", own.connection()]));
    d.commit();
    succeeds(d.run(&["baseline", "--db", own.connection(), "--reason", "adopt"]));
    (own, d)
}

fn validated(connection: &str, check: &str) -> i64 {
    scalar(
        connection,
        &format!(
            "SELECT count(*) FROM pg_catalog.pg_constraint \
              WHERE conname = '{check}' AND convalidated"
        ),
    )
}

/// `revalidate: skip` with a reason on the routine: both checks are put back
/// `NOT VALID`, so a new rule that rejects stored rows still applies, and the
/// plan shows the reason beside each check. New rows are checked.
#[test]
#[ignore = "needs a live PostgreSQL; set PBPS_TEST_PG_DB"]
fn revalidate_skip_puts_both_checks_back_not_valid_with_the_reason() {
    let (own, d) = adopted_checks("put-back-skip");
    let c = own.connection();
    change_rule(&d, "length(t) > 3");
    let function = d.dir.join("schema/app.ok%28text%29.function.yml");
    let text = std::fs::read_to_string(&function).unwrap();
    std::fs::write(
        &function,
        text.replacen(
            "\ndefinition:",
            "\nrevalidate:\n  skip: old labels are grandfathered\ndefinition:",
            1,
        ),
    )
    .unwrap();
    succeeds(d.run(&["fmt"]));
    assert!(
        std::fs::read_to_string(&function)
            .unwrap()
            .contains("skip: old labels are grandfathered"),
        "fmt keeps the answer"
    );
    let (plan, script) = connected_plan(&d, c);
    // The table's check and the domain's, each added `NOT VALID`.
    assert!(
        script.contains(r#"ADD CONSTRAINT "v_ok" CHECK"#),
        "{script}"
    );
    assert!(
        script.contains(r#"ADD CONSTRAINT "label_check" CHECK"#),
        "{script}"
    );
    assert_eq!(script.matches(") NOT VALID;").count(), 2, "{script}");
    assert!(!script.contains("VALIDATE CONSTRAINT"), "{script}");
    let shown = succeeds(d.run(&["plan", "--db", c]));
    assert_eq!(
        stdout(&shown)
            .matches("old labels are grandfathered")
            .count(),
        2,
        "the reason beside each check: {}",
        stdout(&shown)
    );
    // Nothing claims the skipped domain check reads rows: neither its step
    // line nor the domain-validation check (#3383 review).
    let all = format!("{}{}", stdout(&shown), stderr(&shown));
    assert!(!all.contains("validated over every existing row"), "{all}");
    assert!(!all.contains("validates every row"), "{all}");
    assert!(
        all.contains("NOT VALID: the existing rows are not checked"),
        "{all}"
    );
    assert!(all.contains("validates no row"), "{all}");
    // Negative: a skipped check is not also offered the skip.
    assert!(
        !stdout(&shown).contains("would add it NOT VALID"),
        "{}",
        stdout(&shown)
    );
    succeeds(approved_apply(&d, c, &plan, &["--allow", "constraint"]));
    assert_eq!(validated(c, "v_ok"), 0);
    assert_eq!(validated(c, "label_check"), 0);
    let next = succeeds(d.run(&["plan", "--db", c]));
    assert!(stdout(&next).contains("No changes"), "{}", stdout(&next));
}

/// Two checks of one domain over the same rebuilt routine (#3383 review): the
/// second removal starts where the first left the domain, and so does each
/// put-back, so apply's vet and the saved plan's replay both agree with the
/// live domain at every step.
#[test]
#[ignore = "needs a live PostgreSQL; set PBPS_TEST_PG_DB"]
fn two_checks_of_one_domain_are_taken_off_and_put_back_in_turn() {
    let own = OwnDatabase::new(&server(), "two-domain-checks");
    let c = own.connection();
    on_server(
        c,
        "CREATE SCHEMA app; \
         CREATE FUNCTION app.ok(t text) RETURNS boolean LANGUAGE sql IMMUTABLE \
           SET search_path = pg_catalog AS $$ SELECT length(t) > 0 $$; \
         CREATE DOMAIN app.label AS text CONSTRAINT label_check CHECK (app.ok(VALUE)) \
           CONSTRAINT label_also CHECK (app.ok(VALUE || 'x')); \
         CREATE TABLE app.t (id integer PRIMARY KEY, v app.label); \
         INSERT INTO app.t VALUES (1, 'abc'), (2, 'hello')",
    );
    let d = Demo::new("two-domain-checks");
    succeeds(d.run(&["pull", "--db", c]));
    d.commit();
    succeeds(d.run(&["baseline", "--db", c, "--reason", "adopt"]));
    change_rule(&d, "length(t) > 1");
    let (plan, script) = connected_plan(&d, c);
    assert_eq!(
        script.matches("VALIDATE CONSTRAINT").count(),
        2,
        "each check validated once: {script}"
    );
    succeeds(approved_apply(&d, c, &plan, &["--allow", "constraint"]));
    assert_eq!(label_check_validated(c), 1);
    assert_eq!(validated(c, "label_also"), 1);
    let next = succeeds(d.run(&["plan", "--db", c]));
    assert!(stdout(&next).contains("No changes"), "{}", stdout(&next));
}

/// A table check over two routines the plan rebuilds (#3383 review): it is
/// validated unless both say `revalidate: skip`, whichever is woven first.
#[test]
#[ignore = "needs a live PostgreSQL; set PBPS_TEST_PG_DB"]
fn a_check_over_two_rebuilt_routines_skips_only_when_both_do() {
    let own = OwnDatabase::new(&server(), "two-rebuilt-routines");
    let c = own.connection();
    on_server(
        c,
        "CREATE SCHEMA app; \
         CREATE FUNCTION app.ok(t text) RETURNS boolean LANGUAGE sql IMMUTABLE \
           SET search_path = pg_catalog AS $$ SELECT length(t) > 0 $$; \
         CREATE FUNCTION app.ok2(t text) RETURNS boolean LANGUAGE sql IMMUTABLE \
           SET search_path = pg_catalog AS $$ SELECT length(t) < 100 $$; \
         CREATE TABLE app.t (id integer PRIMARY KEY, \
           v text CONSTRAINT v_ok CHECK (app.ok(v) AND app.ok2(v))); \
         INSERT INTO app.t VALUES (1, 'abc')",
    );
    let d = Demo::new("two-rebuilt-routines");
    succeeds(d.run(&["pull", "--db", c]));
    d.commit();
    succeeds(d.run(&["baseline", "--db", c, "--reason", "adopt"]));
    let edit = |file: &str, from: &str, to: &str| {
        let path = d.dir.join("schema").join(file);
        let text = std::fs::read_to_string(&path).unwrap();
        let edited = text.replacen(from, to, 1);
        assert_ne!(edited, text, "{text}");
        std::fs::write(&path, edited).unwrap();
    };
    let skip = "\nrevalidate:\n  skip: grandfathered\ndefinition:";
    change_rule(&d, "length(t) > 1");
    edit(
        "app.ok2%28text%29.function.yml",
        "length(t) < 100",
        "length(t) < 50",
    );
    edit("app.ok%28text%29.function.yml", "\ndefinition:", skip);
    let (_, script) = connected_plan(&d, c);
    assert!(
        !script.contains(") NOT VALID;"),
        "one routine still asks: {script}"
    );
    // The hint names only the routine still without the answer (#3383
    // review): following it must change the plan.
    let shown = stdout(&succeeds(d.run(&["plan", "--db", c])));
    let hint = shown
        .split("`revalidate: skip` on ")
        .nth(1)
        .unwrap_or_else(|| panic!("no hint in:\n{shown}"));
    let hint = hint.split(" would").next().unwrap();
    assert!(hint.contains("ok2"), "{shown}");
    assert!(
        !hint.contains("app.ok(") && !hint.contains("app\".\"ok\"("),
        "{shown}"
    );
    edit("app.ok2%28text%29.function.yml", "\ndefinition:", skip);
    let (_, script) = connected_plan(&d, c);
    assert!(script.contains(") NOT VALID;"), "both skip: {script}");
}

/// A plan that rebuilds the routine one domain check calls and also removes
/// another check from that domain (#3383 review): the plan's loosening and
/// the weave's removal each leave the domain as the other found it.
#[test]
#[ignore = "needs a live PostgreSQL; set PBPS_TEST_PG_DB"]
fn a_rebuild_and_a_removed_check_on_one_domain_apply_together() {
    let own = OwnDatabase::new(&server(), "rebuild-and-removed-domain-check");
    let c = own.connection();
    on_server(
        c,
        "CREATE SCHEMA app; \
         CREATE FUNCTION app.ok(t text) RETURNS boolean LANGUAGE sql IMMUTABLE \
           SET search_path = pg_catalog AS $$ SELECT length(t) > 0 $$; \
         CREATE DOMAIN app.label AS text CONSTRAINT label_check CHECK (app.ok(VALUE)) \
           CONSTRAINT label_old CHECK (length(VALUE) < 1000); \
         CREATE TABLE app.t (id integer PRIMARY KEY, v app.label); \
         INSERT INTO app.t VALUES (1, 'abc')",
    );
    let d = Demo::new("rebuild-and-removed-domain-check");
    succeeds(d.run(&["pull", "--db", c]));
    d.commit();
    succeeds(d.run(&["baseline", "--db", c, "--reason", "adopt"]));
    change_rule(&d, "length(t) > 1");
    let file = d.dir.join("schema/app.label.type.yml");
    let text = std::fs::read_to_string(&file).unwrap();
    let edited: String = text
        .lines()
        .filter(|line| !line.trim_start().starts_with("label_old:"))
        .map(|line| format!("{line}\n"))
        .collect();
    assert_ne!(edited, text, "{text}");
    std::fs::write(&file, edited).unwrap();
    let (plan, script) = connected_plan(&d, c);
    let applied = approved_apply(&d, c, &plan, &["--allow", "constraint"]);
    assert!(applied.status.success(), "{}\n{script}", stderr(&applied));
    assert_eq!(label_check_validated(c), 1);
    let next = succeeds(d.run(&["plan", "--db", c]));
    assert!(stdout(&next).contains("No changes"), "{}", stdout(&next));
}

/// A table check over a function that reads a view the plan also rebuilds
/// (#3383 review): only routines answer `revalidate: skip`, so the view,
/// which cannot carry the answer, does not overrule the function's.
#[test]
#[ignore = "needs a live PostgreSQL; set PBPS_TEST_PG_DB"]
fn a_rebuilt_view_under_a_skipping_function_does_not_overrule_it() {
    let own = OwnDatabase::new(&server(), "skip-over-rebuilt-view");
    let c = own.connection();
    on_server(
        c,
        "CREATE SCHEMA app; \
         CREATE VIEW app.limits AS SELECT 100 AS most; \
         CREATE FUNCTION app.ok(t text) RETURNS boolean LANGUAGE sql STABLE \
           BEGIN ATOMIC SELECT length(t) < (SELECT most FROM app.limits); END; \
         CREATE TABLE app.t (id integer PRIMARY KEY, v text CONSTRAINT v_ok CHECK (app.ok(v))); \
         INSERT INTO app.t VALUES (1, 'abc')",
    );
    let d = Demo::new("skip-over-rebuilt-view");
    succeeds(d.run(&["pull", "--db", c]));
    d.commit();
    succeeds(d.run(&["baseline", "--db", c, "--reason", "adopt"]));
    let edit = |file: &str, from: &str, to: &str| {
        let path = d.dir.join("schema").join(file);
        let text = std::fs::read_to_string(&path).unwrap();
        let edited = text.replacen(from, to, 1);
        assert_ne!(edited, text, "{file}: {text}");
        std::fs::write(&path, edited).unwrap();
    };
    edit("app.limits.view.yml", "100", "50");
    edit(
        "app.ok%28text%29.function.yml",
        "\ndefinition:",
        "\nrevalidate:\n  skip: grandfathered\ndefinition:",
    );
    let (_, script) = connected_plan(&d, c);
    assert!(script.contains("ADD CONSTRAINT \"v_ok\""), "{script}");
    assert!(script.contains(") NOT VALID;"), "{script}");
    let shown = stdout(&succeeds(d.run(&["plan", "--db", c])));
    assert!(!shown.contains("app.limits` would"), "{shown}");
}

/// Two rebuilds in a row under `revalidate: skip` (#3383 review): the first
/// leaves a row the new rule rejects, on purpose, and the second must neither
/// count it nor scan for it before its `NOT VALID` add.
#[test]
#[ignore = "needs a live PostgreSQL; set PBPS_TEST_PG_DB"]
fn a_second_skipped_rebuild_does_not_count_a_grandfathered_row() {
    let own = OwnDatabase::new(&server(), "skip-twice");
    let c = own.connection();
    on_server(
        c,
        "CREATE SCHEMA app; \
         CREATE FUNCTION app.ok(t text) RETURNS boolean LANGUAGE sql IMMUTABLE \
           SET search_path = pg_catalog AS $$ SELECT length(t) > 0 $$; \
         CREATE TABLE app.t (id integer PRIMARY KEY, v text CONSTRAINT v_ok CHECK (app.ok(v))); \
         INSERT INTO app.t VALUES (1, 'abc')",
    );
    let d = Demo::new("skip-twice");
    succeeds(d.run(&["pull", "--db", c]));
    d.commit();
    succeeds(d.run(&["baseline", "--db", c, "--reason", "adopt"]));
    let function = d.dir.join("schema/app.ok%28text%29.function.yml");
    let text = std::fs::read_to_string(&function).unwrap();
    std::fs::write(
        &function,
        text.replacen(
            "\ndefinition:",
            "\nrevalidate:\n  skip: grandfathered\ndefinition:",
            1,
        )
        .replace("length(t) > 0", "length(t) > 3"),
    )
    .unwrap();
    let (plan, _) = connected_plan(&d, c);
    succeeds(approved_apply(&d, c, &plan, &["--allow", "constraint"]));
    assert_eq!(validated(c, "v_ok"), 0);
    // 'abc' now fails the installed rule; a second skipped rebuild applies.
    let text = std::fs::read_to_string(&function).unwrap();
    std::fs::write(&function, text.replace("length(t) > 3", "length(t) > 4")).unwrap();
    let (plan, script) = connected_plan(&d, c);
    let applied = approved_apply(&d, c, &plan, &["--allow", "constraint"]);
    assert!(applied.status.success(), "{}\n{script}", stderr(&applied));
    assert_eq!(validated(c, "v_ok"), 0);
    // Then the skip is removed and the rule relaxed so 'abc' passes again:
    // the check is put back validated, judged by the new routine and not
    // counted beforehand against the installed one, which 'abc' fails
    // (#3383 review).
    let text = std::fs::read_to_string(&function).unwrap();
    std::fs::write(
        &function,
        text.replace("\nrevalidate:\n  skip: grandfathered", "")
            .replace("length(t) > 4", "length(t) > 0"),
    )
    .unwrap();
    let (plan, script) = connected_plan(&d, c);
    let applied = approved_apply(&d, c, &plan, &["--allow", "constraint"]);
    assert!(applied.status.success(), "{}\n{script}", stderr(&applied));
    assert_eq!(validated(c, "v_ok"), 1);
}

/// The skip removed, the rule relaxed and the check edited in one plan
/// (#3383 review): the differ's own `ADD` of the edited check is judged by
/// the new routine, so it is not counted beforehand against the installed
/// one, which the grandfathered row fails.
#[test]
#[ignore = "needs a live PostgreSQL; set PBPS_TEST_PG_DB"]
fn an_edited_check_over_a_relaxed_routine_is_not_counted_by_the_old_one() {
    let own = OwnDatabase::new(&server(), "edit-relaxed");
    let c = own.connection();
    on_server(
        c,
        "CREATE SCHEMA app; \
         CREATE FUNCTION app.ok(t text) RETURNS boolean LANGUAGE sql IMMUTABLE \
           SET search_path = pg_catalog AS $$ SELECT length(t) > 0 $$; \
         CREATE TABLE app.t (id integer PRIMARY KEY, v text CONSTRAINT v_ok CHECK (app.ok(v))); \
         INSERT INTO app.t VALUES (1, 'abc')",
    );
    let d = Demo::new("edit-relaxed");
    succeeds(d.run(&["pull", "--db", c]));
    d.commit();
    succeeds(d.run(&["baseline", "--db", c, "--reason", "adopt"]));
    let function = d.dir.join("schema/app.ok%28text%29.function.yml");
    let text = std::fs::read_to_string(&function).unwrap();
    std::fs::write(
        &function,
        text.replacen(
            "\ndefinition:",
            "\nrevalidate:\n  skip: grandfathered\ndefinition:",
            1,
        )
        .replace("length(t) > 0", "length(t) > 3"),
    )
    .unwrap();
    let (plan, _) = connected_plan(&d, c);
    succeeds(approved_apply(&d, c, &plan, &["--allow", "constraint"]));
    let table = d.dir.join("schema/app.t.yml");
    let declared = std::fs::read_to_string(&table).unwrap();
    let edited = declared.replace("app.ok(v)", "app.ok(v) AND id > 0");
    assert_ne!(edited, declared, "{declared}");
    let text = std::fs::read_to_string(&function).unwrap();
    std::fs::write(
        &function,
        text.replace("\nrevalidate:\n  skip: grandfathered", "")
            .replace("length(t) > 3", "length(t) > 0"),
    )
    .unwrap();
    std::fs::write(&table, &edited).unwrap();
    let (plan, script) = connected_plan(&d, c);
    let applied = approved_apply(&d, c, &plan, &["--allow", "constraint"]);
    assert!(applied.status.success(), "{}\n{script}", stderr(&applied));
    assert_eq!(validated(c, "v_ok"), 1);
    // Negative: a row the new rule rejects still fails at the `ADD`, inside
    // the transaction, and nothing changes.
    on_server(
        c,
        "ALTER TABLE app.t DROP CONSTRAINT v_ok; INSERT INTO app.t VALUES (2, '')",
    );
    on_server(
        c,
        "ALTER TABLE app.t ADD CONSTRAINT v_ok CHECK (app.ok(v) AND id > 0) NOT VALID",
    );
    let text = std::fs::read_to_string(&function).unwrap();
    std::fs::write(&function, text.replace("length(t) > 0", "length(t) > 1")).unwrap();
    std::fs::write(&table, &declared).unwrap();
    let (plan, script) = connected_plan(&d, c);
    let applied = approved_apply(&d, c, &plan, &["--allow", "constraint"]);
    assert!(!applied.status.success(), "{script}");
    assert_eq!(validated(c, "v_ok"), 0);
}

/// A check over two rebuilt routines where one calls the other, so the outer
/// one's drop and create enclose the inner one's (#3383 review). The check is
/// already put back after both creates when the inner routine is woven, yet
/// that routine's answer still counts: one `skip` is not enough, whichever of
/// the two carries it.
#[test]
#[ignore = "needs a live PostgreSQL; set PBPS_TEST_PG_DB"]
fn a_check_over_nested_rebuilt_routines_skips_only_when_both_do() {
    for skipping in [
        "app.ok%28text%29.function.yml",
        "app.ok2%28text%29.function.yml",
    ] {
        let name = format!("nested-rebuilt-{}", skipping.len());
        let own = OwnDatabase::new(&server(), &name);
        let c = own.connection();
        on_server(
            c,
            "CREATE SCHEMA app; \
             CREATE FUNCTION app.ok2(t text) RETURNS boolean LANGUAGE sql IMMUTABLE \
               BEGIN ATOMIC SELECT length(t) < 100; END; \
             CREATE FUNCTION app.ok(t text) RETURNS boolean LANGUAGE sql IMMUTABLE \
               BEGIN ATOMIC SELECT length(t) > 0 AND app.ok2(t); END; \
             CREATE TABLE app.t (id integer PRIMARY KEY, \
               v text CONSTRAINT v_ok CHECK (app.ok(v) AND app.ok2(v))); \
             INSERT INTO app.t VALUES (1, 'abc')",
        );
        let d = Demo::new(&name);
        succeeds(d.run(&["pull", "--db", c]));
        d.commit();
        succeeds(d.run(&["baseline", "--db", c, "--reason", "adopt"]));
        let edit = |file: &str, from: &str, to: &str| {
            let path = d.dir.join("schema").join(file);
            let text = std::fs::read_to_string(&path).unwrap();
            let edited = text.replacen(from, to, 1);
            assert_ne!(edited, text, "{file}: {text}");
            std::fs::write(&path, edited).unwrap();
        };
        edit("app.ok2%28text%29.function.yml", "< 100", "< 50");
        edit("app.ok%28text%29.function.yml", "> 0", "> 1");
        edit(
            skipping,
            "\ndefinition:",
            "\nrevalidate:\n  skip: grandfathered\ndefinition:",
        );
        let (_, script) = connected_plan(&d, c);
        assert!(script.contains("ADD CONSTRAINT \"v_ok\""), "{script}");
        assert!(
            !script.contains(") NOT VALID;"),
            "only {skipping} skips: {script}"
        );
    }
}

/// A domain renamed in the plan that rebuilds the routine its check calls is
/// refused, with two plans as the way through (#3383 review, #3390): until
/// one replay of the domain per step exists, the rename's statement would not
/// carry the domain as it stands between the two halves.
#[test]
#[ignore = "needs a live PostgreSQL; set PBPS_TEST_PG_DB"]
fn a_domain_renamed_while_its_check_is_put_back_is_refused() {
    let (own, d) = adopted_domain("renamed-domain-check");
    let c = own.connection();
    let schema = d.dir.join("schema");
    let old = schema.join("app.label.type.yml");
    let text = std::fs::read_to_string(&old).unwrap_or_else(|e| {
        panic!(
            "{e}: {:?}",
            std::fs::read_dir(&schema).unwrap().collect::<Vec<_>>()
        )
    });
    std::fs::remove_file(&old).unwrap();
    std::fs::write(
        schema.join("app.tag.type.yml"),
        text.replacen(
            "domain: app.label",
            "domain: app.tag\nrenamed_from: app.label",
            1,
        ),
    )
    .unwrap();
    let table = schema.join("app.t.yml");
    let t = std::fs::read_to_string(&table).unwrap();
    std::fs::write(&table, t.replace("app.label", "app.tag")).unwrap();
    change_rule(&d, "length(t) > 1");
    succeeds(d.run(&["plan"]));
    d.commit();
    let refused = d.run(&["plan", "--db", c]);
    assert!(!refused.status.success(), "{}", stdout(&refused));
    let err = stderr(&refused);
    assert!(
        err.contains("rename the domain and rebuild in separate plans"),
        "{err}"
    );
    assert!(err.contains("label_check"), "{err}");
    // Negative: the same rename and rebuild, with the check dropped from the
    // declaration, has nothing to put back and plans (#3383 review).
    let tag = schema.join("app.tag.type.yml");
    let declared = std::fs::read_to_string(&tag).unwrap();
    let kept: String = declared
        .lines()
        .filter(|line| !line.trim_start().starts_with("label_check:"))
        .map(|line| format!("{line}\n"))
        .collect();
    assert_ne!(kept, declared, "{declared}");
    std::fs::write(&tag, &kept).unwrap();
    succeeds(d.run(&["plan"]));
    d.commit();
    succeeds(d.run(&["plan", "--db", c]));
    // And the rename alone, with the check kept and the routine as it is.
    std::fs::write(&tag, &declared).unwrap();
    let function = d.dir.join("schema/app.ok%28text%29.function.yml");
    let body = std::fs::read_to_string(&function).unwrap();
    std::fs::write(&function, body.replace("length(t) > 1", "length(t) > 0")).unwrap();
    succeeds(d.run(&["plan"]));
    d.commit();
    succeeds(d.run(&["plan", "--db", c]));
}
