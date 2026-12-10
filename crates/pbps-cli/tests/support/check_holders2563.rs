//! A function a CHECK or DEFAULT calls is changed in place on SQL Server: the
//! holder blocks `CREATE OR ALTER` with 3729, so the plan takes it off before
//! the change and puts it back after, validated (#2563 slice 4, DEC-2563.14).
use super::*;

const FUNCTION: &str = "CREATE FUNCTION app.f(@x int) RETURNS int AS BEGIN RETURN @x END";

/// Holds unless `ck_t` stands on `app.t`, enabled and trusted. A missing check
/// is not "trusted": a scalar read of its flag would give NULL, and `NULL <> 0`
/// would let a lost check pass (#3410 review).
const TRUSTED_CK_T: &str = "IF NOT EXISTS (SELECT 1 FROM sys.check_constraints \
     WHERE name = 'ck_t' AND parent_object_id = OBJECT_ID('app.t') \
     AND is_disabled = 0 AND is_not_trusted = 0)";

/// Adopts a database holding `setup`, then edits `RETURN @x` to `RETURN <to>`
/// in the declarations and writes a connected plan of the edit.
fn adopted(
    connection: &str,
    slug: &str,
    setup: &str,
    to: &str,
) -> (Demo, std::path::PathBuf, String) {
    on_server(connection, "CREATE SCHEMA app");
    on_server(connection, FUNCTION);
    on_server(connection, setup);
    let d = Demo::new(slug);
    let pulled = d.run(&["pull", "--db", connection]);
    assert_eq!(code(&pulled), 0, "{}", stderr(&pulled));
    d.commit();
    let baseline = d.run(&["baseline", "--db", connection, "--reason", "adopt"]);
    assert_eq!(code(&baseline), 0, "{}", stderr(&baseline));
    let mut edited = 0;
    edit(&d.dir.join("schema"), to, &mut edited);
    assert_eq!(edited, 1, "the function's declaration was not found");
    let plan = d.dir.join("plan.json");
    let sql = d.dir.join("plan.sql");
    let planned = d.run(&[
        "plan",
        "--db",
        connection,
        "--out",
        plan.to_str().unwrap(),
        "--sql",
        sql.to_str().unwrap(),
    ]);
    assert_eq!(
        code(&planned),
        0,
        "{}{}",
        stdout(&planned),
        stderr(&planned)
    );
    let shown = format!(
        "{}\n{}",
        stdout(&planned),
        std::fs::read_to_string(&sql).unwrap()
    );
    (d, plan, shown)
}

fn edit(path: &std::path::Path, to: &str, edited: &mut usize) {
    for e in std::fs::read_dir(path).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            edit(&p, to, edited);
        } else {
            let old = std::fs::read_to_string(&p).unwrap();
            if old.contains("RETURN @x END") {
                std::fs::write(
                    &p,
                    old.replace("RETURN @x END", &format!("RETURN {to} END")),
                )
                .unwrap();
                *edited += 1;
            }
        }
    }
}

fn apply(d: &Demo, connection: &str, plan: &std::path::Path) -> Output {
    d.run(&[
        "apply",
        "--db",
        connection,
        "--plan",
        plan.to_str().unwrap(),
        "--checksum",
        &plan_checksum(plan),
        "--allow",
        "constraint",
    ])
}

#[test]
#[ignore = "needs live mssql"]
fn a_check_over_a_function_changed_in_place_is_put_back_and_validated() {
    let server = std::env::var("PBPS_TEST_DB").unwrap();
    let own = OwnDatabase::new(&server, "check_holder2563");
    let connection = own.connection();
    let (d, plan, shown) = adopted(
        connection,
        "check-holder2563",
        "CREATE TABLE app.t (c int CONSTRAINT ck_t CHECK (app.f(c) > 0)); INSERT app.t VALUES (5)",
        "@x + 1",
    );
    // Off before the change and back after it, as one validated ADD.
    let off = shown.find("DROP CONSTRAINT [ck_t]").expect(&shown);
    let change = shown.find("CREATE OR ALTER FUNCTION").expect(&shown);
    let back = shown.find("ADD CONSTRAINT [ck_t]").expect(&shown);
    assert!(off < change && change < back, "{shown}");
    assert!(!shown.contains("NOCHECK"), "{shown}");
    // The plan states what putting it back costs: Sch-M while every row is
    // read, and how many rows there are.
    let report = d.run(&["plan", "--db", connection, "--format", "json"]);
    assert_eq!(code(&report), 0, "{}", stderr(&report));
    let report: serde_json::Value = serde_json::from_str(&stdout(&report)).unwrap();
    let saved: pbps_model::SavedPlan =
        serde_json::from_str(&std::fs::read_to_string(&plan).unwrap()).unwrap();
    let at = saved
        .changes
        .changes
        .iter()
        .position(|p| {
            matches!(&p.change, pbps_model::Change::Constraint(
                pbps_model::ConstraintChange::AddCheck { name, .. }) if name.raw() == "ck_t")
        })
        .expect("the check is put back");
    // Its rows are judged by the new function when it is added, not counted
    // beforehand with the old one.
    assert_eq!(
        saved.changes.changes[at].strategy.revalidate,
        pbps_model::Revalidate::Rebuilt
    );
    let cost = &report["data"]["cost"]["changes"][at];
    assert_eq!(cost["lock"], "Sch-M", "{cost}");
    assert_eq!(cost["blocks"], "reads and writes", "{cost}");
    assert_eq!(cost["reads"]["value"], "every_row", "{cost}");
    assert_eq!(cost["rows"]["count"], 1, "{cost}");
    let applied = apply(&d, connection, &plan);
    assert_eq!(
        code(&applied),
        0,
        "{}{}",
        stdout(&applied),
        stderr(&applied)
    );
    on_server(
        connection,
        &format!(
            "{TRUSTED_CK_T} THROW 51000, 'the put-back check is missing or not trusted', 1; \
             IF app.f(1) <> 2 THROW 51000, 'the function was not changed', 1;"
        ),
    );
    let verified = d.run(&["verify", "--db", connection]);
    assert_eq!(
        code(&verified),
        0,
        "{}{}",
        stdout(&verified),
        stderr(&verified)
    );
}

#[test]
#[ignore = "needs live mssql"]
fn a_row_the_changed_function_rejects_rolls_the_apply_back() {
    let server = std::env::var("PBPS_TEST_DB").unwrap();
    let own = OwnDatabase::new(&server, "check_reject2563");
    let connection = own.connection();
    let (d, plan, _) = adopted(
        connection,
        "check-reject2563",
        "CREATE TABLE app.t (c int CONSTRAINT ck_t CHECK (app.f(c) > 0)); INSERT app.t VALUES (5)",
        "@x - 10",
    );
    let applied = apply(&d, connection, &plan);
    assert_ne!(code(&applied), 0, "{}", stdout(&applied));
    assert!(stderr(&applied).contains("ck_t"), "{}", stderr(&applied));
    // Nothing of the plan stays: the old function, the check, trusted.
    on_server(
        connection,
        &format!(
            "IF app.f(1) <> 1 THROW 51000, 'the function change was kept', 1; \
             {TRUSTED_CK_T} THROW 51000, 'the check was not restored as it stood', 1;"
        ),
    );
}

#[test]
#[ignore = "needs live mssql"]
fn a_default_over_a_function_changed_in_place_is_put_back() {
    let server = std::env::var("PBPS_TEST_DB").unwrap();
    let own = OwnDatabase::new(&server, "default_holder2563");
    let connection = own.connection();
    let (d, plan, shown) = adopted(
        connection,
        "default-holder2563",
        "CREATE TABLE app.t (id int IDENTITY, c int CONSTRAINT df_t DEFAULT (app.f(1)))",
        "@x + 1",
    );
    assert!(shown.contains("CREATE OR ALTER FUNCTION"), "{shown}");
    let applied = apply(&d, connection, &plan);
    assert_eq!(
        code(&applied),
        0,
        "{}{}",
        stdout(&applied),
        stderr(&applied)
    );
    on_server(
        connection,
        "INSERT app.t DEFAULT VALUES; \
         IF (SELECT c FROM app.t) <> 2 THROW 51000, 'the restored default did not call the new function', 1;",
    );
    let verified = d.run(&["verify", "--db", connection]);
    assert_eq!(
        code(&verified),
        0,
        "{}{}",
        stdout(&verified),
        stderr(&verified)
    );
}

#[test]
#[ignore = "needs live mssql"]
fn a_function_no_check_or_default_calls_is_changed_alone() {
    let server = std::env::var("PBPS_TEST_DB").unwrap();
    let own = OwnDatabase::new(&server, "no_holder2563");
    let connection = own.connection();
    let (d, plan, shown) = adopted(
        connection,
        "no-holder2563",
        "CREATE TABLE app.t (c int CONSTRAINT ck_t CHECK (c > 0))",
        "@x + 1",
    );
    assert!(!shown.contains("DROP CONSTRAINT"), "{shown}");
    let applied = apply(&d, connection, &plan);
    assert_eq!(
        code(&applied),
        0,
        "{}{}",
        stdout(&applied),
        stderr(&applied)
    );
}
