//! A server database whose ledger tables were dropped, as an ORM's push or
//! migrate drops the tables it does not know (#3096, DEC-3096.2).
//!
//! The refused apply used to take the lock first, and taking the lock creates
//! the ledger's tables. Measured on PostgreSQL 18 and SQL Server 17: afterwards
//! the database held both again, empty, and the refusal described them as "a
//! ledger but no entries".
//!
//! The readers told such a database apart from a new one by nothing at all:
//! each said pbps had never recorded a state there (DEC-3096.3).

use pbps_db::{Conn, Driver};

use super::{Demo, OwnDatabase, code, on_server, plan_checksum, stderr, stdout};

/// One count, cast so that both engines answer it as a `bigint`.
fn count(connection: &str, driver: Driver, sql: &str) -> i64 {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let mut conn = Conn::connect(driver, connection).await.unwrap();
            conn.query(sql).await.unwrap()[0]
                .try_get_at::<i64>(0)
                .unwrap()
                .unwrap()
        })
}

fn ledger_schema(driver: Driver) -> &'static str {
    match driver {
        Driver::Postgres => "public",
        Driver::Mssql => "dbo",
        Driver::Sqlite => unreachable!("a server engine"),
    }
}

/// How many of the ledger's two tables the database holds.
fn ledger_tables(connection: &str, driver: Driver) -> i64 {
    count(
        connection,
        driver,
        &format!(
            "SELECT CAST(COUNT(*) AS bigint) FROM information_schema.tables \
             WHERE table_schema = '{}' AND table_name IN ('__pbps_state', '__pbps_lock')",
            ledger_schema(driver)
        ),
    )
}

fn columns_of_app_t(connection: &str, driver: Driver) -> i64 {
    count(
        connection,
        driver,
        "SELECT CAST(COUNT(*) AS bigint) FROM information_schema.columns \
         WHERE table_schema = 'app' AND table_name = 't'",
    )
}

fn ok(o: std::process::Output) {
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
}

/// Declares one more column and saves the connected plan for it.
fn saved_plan_adding(d: &Demo, connection: &str, columns: &str, out: &str) -> (String, String) {
    std::fs::write(
        d.dir.join("schema/app.t.yml"),
        format!("table: app.t\ncolumns:\n{columns}primary_key: [id]\n"),
    )
    .unwrap();
    ok(d.run(&["plan"]));
    d.commit();
    let plan = d.dir.join(out);
    ok(d.run(&["plan", "--db", connection, "--out", plan.to_str().unwrap()]));
    let checksum = plan_checksum(&plan);
    (plan.to_str().unwrap().to_owned(), checksum)
}

pub(super) fn apply_refuses_before_recreating_the_ledger(server: &str, driver: Driver) {
    let own = OwnDatabase::new(server, "dropped_ledger3096");
    let connection = own.connection();
    let ledger = ledger_schema(driver);
    on_server(connection, "CREATE SCHEMA app");
    let d = Demo::new("dropped-ledger3096");
    let id = "  id: {type: bigint, nullable: false}\n";
    let note = "  note: {type: varchar(20), nullable: true}\n";
    let tag = "  tag: {type: varchar(20), nullable: true}\n";
    std::fs::write(
        d.dir.join("schema/app.t.yml"),
        format!("table: app.t\ncolumns:\n{id}primary_key: [id]\n"),
    )
    .unwrap();
    ok(d.run(&["plan"]));
    d.commit();
    ok(d.run(&["bootstrap", "--db", connection]));
    assert_eq!(ledger_tables(connection, driver), 2, "the premise");

    // Negative: the check is whether the recorded state is there, not whether
    // every ledger table is. A database that lost only its lock table still
    // applies, and the lock table is made again as on first use.
    let (plan, checksum) = saved_plan_adding(&d, connection, &format!("{id}{note}"), "note.json");
    on_server(connection, &format!("DROP TABLE {ledger}.__pbps_lock"));
    assert_eq!(ledger_tables(connection, driver), 1, "the premise");
    ok(d.run(&[
        "apply",
        "--db",
        connection,
        "--plan",
        &plan,
        "--checksum",
        &checksum,
    ]));
    assert_eq!(ledger_tables(connection, driver), 2);
    assert_eq!(columns_of_app_t(connection, driver), 2);

    // Both tables gone, as an ORM's push leaves them: refused before the lock,
    // so nothing is created and the declared table is untouched.
    let (plan, checksum) =
        saved_plan_adding(&d, connection, &format!("{id}{note}{tag}"), "tag.json");
    on_server(connection, &format!("DROP TABLE {ledger}.__pbps_state"));
    on_server(connection, &format!("DROP TABLE {ledger}.__pbps_lock"));
    assert_eq!(ledger_tables(connection, driver), 0, "the premise");
    let refused = d.run(&[
        "apply",
        "--db",
        connection,
        "--plan",
        &plan,
        "--checksum",
        &checksum,
    ]);
    assert_eq!(
        code(&refused),
        1,
        "{}{}",
        stdout(&refused),
        stderr(&refused)
    );
    let text = stderr(&refused);
    for phrase in [
        "has no pbps ledger",
        "as queried (entry #2)",
        "were removed after the plan was made",
        "not the database the plan was made against",
        "Nothing was changed",
        "pbps baseline",
    ] {
        assert!(text.contains(phrase), "missing {phrase:?} in {text}");
    }
    assert!(!text.contains("has a ledger but no entries"), "{text}");
    assert_eq!(
        ledger_tables(connection, driver),
        0,
        "the refused apply created the ledger's tables again"
    );
    assert_eq!(columns_of_app_t(connection, driver), 2);
}

/// A server database that holds a declared table but no ledger is not a new
/// one: a connected plan and a drift check say both possibilities, never
/// managed or its ledger removed, and create nothing (DEC-3096.3).
pub(super) fn readers_name_both_possibilities(server: &str, driver: Driver) {
    let own = OwnDatabase::new(server, "no_ledger3096");
    let connection = own.connection();
    let ledger = ledger_schema(driver);
    on_server(connection, "CREATE SCHEMA app");
    let d = Demo::new("no-ledger3096");
    std::fs::write(
        d.dir.join("schema/app.t.yml"),
        "table: app.t\ncolumns:\n  id: {type: bigint, nullable: false}\nprimary_key: [id]\n",
    )
    .unwrap();
    ok(d.run(&["plan"]));
    d.commit();
    ok(d.run(&["bootstrap", "--db", connection]));
    on_server(connection, &format!("DROP TABLE {ledger}.__pbps_state"));
    on_server(connection, &format!("DROP TABLE {ledger}.__pbps_lock"));
    assert_eq!(ledger_tables(connection, driver), 0, "the premise");

    for command in ["plan", "verify"] {
        let o = d.run(&[command, "--db", connection]);
        let text = format!("{}{}", stdout(&o), stderr(&o));
        assert_ne!(code(&o), 0, "{command}: {text}");
        for phrase in [
            "has no pbps ledger, but holds 1 of the declared object(s): app.t",
            "Either pbps never managed it, or its ledger was removed",
            "pbps baseline --reason ...",
        ] {
            assert!(
                text.contains(phrase),
                "{command}: missing {phrase:?} in {text}"
            );
        }
        assert!(
            !text.contains("never recorded a state here"),
            "{command}: {text}"
        );
    }
    assert_eq!(
        ledger_tables(connection, driver),
        0,
        "a reader created the ledger's tables"
    );

    // Negative: with the declared table gone too, the database is new.
    on_server(connection, "DROP TABLE app.t");
    let o = d.run(&["plan", "--db", connection]);
    let text = format!("{}{}", stdout(&o), stderr(&o));
    assert!(
        text.contains("pbps has never recorded a state here"),
        "{text}"
    );
    assert!(!text.contains("has no pbps ledger, but holds"), "{text}");

    // A declared routine counts too. PostgreSQL identifies one by its argument
    // types, under the spelling the engine gives them: declared with an alias,
    // it is still the routine the database holds, and `doctor` says so as
    // `plan` does. SQL Server identifies a function by its name alone.
    let (declared, created) = match driver {
        Driver::Postgres => (
            "function: app.f(int)\npublic_execute: true\n\ndefinition: |-\n  \
             (x int) RETURNS integer LANGUAGE sql IMMUTABLE SET search_path = pg_catalog AS $$ SELECT x $$\n",
            "CREATE FUNCTION app.f(x int) RETURNS integer LANGUAGE sql IMMUTABLE \
             SET search_path = pg_catalog AS $$ SELECT x $$",
        ),
        Driver::Mssql => (
            "function: app.f\ndefinition: |-\n  (@a int) RETURNS int AS BEGIN RETURN @a END\n",
            "CREATE FUNCTION app.f(@a int) RETURNS int AS BEGIN RETURN @a END",
        ),
        Driver::Sqlite => unreachable!("SQLite declares no routines"),
    };
    std::fs::write(d.dir.join("schema/app.f.function.yml"), declared).unwrap();
    ok(d.run(&["plan"]));
    d.commit();
    on_server(connection, created);
    for command in ["doctor", "plan"] {
        let o = d.run(&[command, "--db", connection]);
        let text = format!("{}{}", stdout(&o), stderr(&o));
        assert!(
            text.contains("has no pbps ledger, but holds 1 of the declared object(s): app.f"),
            "{command}: {text}"
        );
    }
}
