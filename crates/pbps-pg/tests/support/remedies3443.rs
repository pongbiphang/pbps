//! Every statement form `doctor --plan` can offer as a remedy, run on
//! PostgreSQL 16 and 18 (#3443, DEC-3443.2).
//!
//! A remedy is offered as a statement only in a form this test runs. Each
//! form is built by the writer from raw names, with a backslash, a dot, a
//! quote and a newline among them, then run as the superuser for an account
//! that held nothing; afterwards the catalog, asked by the same raw names,
//! says the account holds what the statement gave. So a statement is shown to
//! name the exact object and to be accepted, and not only to look right.

use pbps_db::doctor::{Remedy, Right, Securable};
use pbps_db::{Conn, Driver, Param};
use pbps_model::{GrantTarget, ObjectName, Permission};

fn quoted(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// The remedy's statement for `account`, which is a plain role name here.
fn statement(remedy: &Remedy, account: &str) -> String {
    match remedy {
        Remedy::Statement { before, after } => format!("{before}{}{after}", quoted(account)),
        Remedy::Instruction(said) => panic!("an instruction where a statement is a form: {said}"),
    }
}

async fn held(conn: &mut Conn, sql: &str, params: &[Param<'_>]) -> bool {
    let rows = conn
        .query_with(sql, params)
        .await
        .unwrap_or_else(|e| panic!("{sql}: {e}"));
    let row = rows
        .first()
        .expect("the object is there under its raw name");
    row.try_get::<bool>("held").unwrap().expect("not null")
}

/// Whether `account` holds `what` on the table, found by its raw names.
async fn table_holds(conn: &mut Conn, on: &ObjectName, account: &str, what: &str) -> bool {
    let sql = "SELECT pg_catalog.has_table_privilege($3::text::name, c.oid, $4) AS held
                 FROM pg_catalog.pg_class c
                 JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace
                WHERE n.nspname = $1 AND c.relname = $2";
    let (schema, name) = (&on.schema, &on.name);
    let params = [
        Param::Str(schema),
        Param::Str(name),
        Param::Str(account),
        Param::Str(what),
    ];
    held(conn, sql, &params).await
}

async fn column_holds(conn: &mut Conn, on: &ObjectName, column: &str, account: &str) -> bool {
    let sql = "SELECT pg_catalog.has_column_privilege($4::text::name, c.oid, $3, 'UPDATE') AS held
                 FROM pg_catalog.pg_class c
                 JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace
                WHERE n.nspname = $1 AND c.relname = $2";
    let params = [
        Param::Str(&on.schema),
        Param::Str(&on.name),
        Param::Str(column),
        Param::Str(account),
    ];
    held(conn, sql, &params).await
}

async fn schema_holds(conn: &mut Conn, schema: &str, account: &str, what: &str) -> bool {
    let sql = "SELECT pg_catalog.has_schema_privilege($2::text::name, n.oid, $3) AS held
                 FROM pg_catalog.pg_namespace n WHERE n.nspname = $1";
    let params = [Param::Str(schema), Param::Str(account), Param::Str(what)];
    held(conn, sql, &params).await
}

async fn owns_table(conn: &mut Conn, on: &ObjectName, account: &str) -> bool {
    let sql = "SELECT pg_catalog.pg_get_userbyid(c.relowner) = $3 AS held
                 FROM pg_catalog.pg_class c
                 JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace
                WHERE n.nspname = $1 AND c.relname = $2";
    let params = [
        Param::Str(&on.schema),
        Param::Str(&on.name),
        Param::Str(account),
    ];
    held(conn, sql, &params).await
}

async fn owns_schema(conn: &mut Conn, schema: &str, account: &str) -> bool {
    let sql = "SELECT pg_catalog.pg_get_userbyid(n.nspowner) = $2 AS held
                 FROM pg_catalog.pg_namespace n WHERE n.nspname = $1";
    held(conn, sql, &[Param::Str(schema), Param::Str(account)]).await
}

async fn clear(conn: &mut Conn, schemas: &[String], account: &str) {
    for schema in schemas {
        conn.execute(&format!("DROP SCHEMA IF EXISTS {} CASCADE", quoted(schema)))
            .await
            .ok();
    }
    let role = quoted(account);
    conn.execute(&format!("DROP OWNED BY {role}")).await.ok();
    conn.execute(&format!("DROP ROLE IF EXISTS {role}"))
        .await
        .ok();
}

async fn run(conn: &mut Conn, account: &str, remedy: Remedy) -> String {
    let sql = statement(&remedy, account);
    conn.execute(&sql)
        .await
        .unwrap_or_else(|e| panic!("{sql}: {e}"));
    sql
}

async fn measure(base: &str) {
    let pid = std::process::id();
    let account = format!("pbps_r3443_a_{pid}");
    // A backslash and a newline in a schema, and in tables and a column.
    let schemas = [format!("pbps_r3443_{pid}"), format!("odd\\{pid}\nschema")];
    let tables = ["plain", "back\\slash", "new\nline", "dot.and\"quote"];
    let columns = ["a", "b c\\d"];
    let mut conn = Conn::connect(Driver::Postgres, base)
        .await
        .expect("connect as the superuser");
    clear(&mut conn, &schemas, &account).await;
    let mut make = vec![format!("CREATE ROLE {}", quoted(&account))];
    for schema in &schemas {
        make.push(format!("CREATE SCHEMA {}", quoted(schema)));
        for table in tables {
            let (c0, c1) = (quoted(columns[0]), quoted(columns[1]));
            make.push(format!(
                "CREATE TABLE {}.{} ({c0} int, {c1} int)",
                quoted(schema),
                quoted(table)
            ));
        }
    }
    for sql in &make {
        conn.execute(sql)
            .await
            .unwrap_or_else(|e| panic!("{sql}: {e}"));
    }
    let write = |right: &Right, on: &Securable| pbps_pg::doctor::remedy(right, on, None);

    for schema in &schemas {
        for table in tables {
            let on = ObjectName::new(schema.as_str(), table);
            // `GRANT <word> ON TABLE`
            assert!(!table_holds(&mut conn, &on, &account, "SELECT").await);
            let said = write(
                &Right::Privilege("SELECT"),
                &Securable::Relation(on.clone()),
            );
            let sql = run(&mut conn, &account, said).await;
            assert!(
                table_holds(&mut conn, &on, &account, "SELECT").await,
                "{sql}"
            );
            // `GRANT <word> (<columns>) ON TABLE`, and no more than that
            let names: std::collections::BTreeSet<_> =
                columns.iter().map(|c| (*c).into()).collect();
            let said = write(
                &Right::Privilege("UPDATE"),
                &Securable::Columns(on.clone(), names),
            );
            let sql = run(&mut conn, &account, said).await;
            for column in columns {
                assert!(
                    column_holds(&mut conn, &on, column, &account).await,
                    "{sql}"
                );
            }
            assert!(
                !table_holds(&mut conn, &on, &account, "UPDATE").await,
                "{sql}"
            );
            // `... WITH GRANT OPTION`
            let target = Securable::Grant(GrantTarget::Object(on.clone()));
            assert!(!table_holds(&mut conn, &on, &account, "SELECT WITH GRANT OPTION").await);
            let sql = run(
                &mut conn,
                &account,
                write(&Right::GrantOption(Permission::Select), &target),
            )
            .await;
            assert!(
                table_holds(&mut conn, &on, &account, "SELECT WITH GRANT OPTION").await,
                "{sql}"
            );
            // `ALTER TABLE ... OWNER TO`, by ownership and by the drop's right
            for right in [Right::Ownership, Right::Drop] {
                let said = write(&right, &Securable::Relation(on.clone()));
                let sql = run(&mut conn, &account, said).await;
                assert!(owns_table(&mut conn, &on, &account).await, "{sql}");
                conn.execute(&format!(
                    "ALTER TABLE {}.{} OWNER TO CURRENT_USER",
                    quoted(schema),
                    quoted(table)
                ))
                .await
                .unwrap();
            }
        }
        // `GRANT <word> ON SCHEMA`, with the grant option, and its ownership
        for word in ["USAGE", "CREATE"] {
            assert!(!schema_holds(&mut conn, schema, &account, word).await);
            let said = write(&Right::Privilege(word), &Securable::Schema(schema.clone()));
            let sql = run(&mut conn, &account, said).await;
            assert!(
                schema_holds(&mut conn, schema, &account, word).await,
                "{sql}"
            );
        }
        let target = Securable::Grant(GrantTarget::Schema(schema.clone()));
        let sql = run(
            &mut conn,
            &account,
            write(&Right::GrantOption(Permission::Usage), &target),
        )
        .await;
        assert!(
            schema_holds(&mut conn, schema, &account, "USAGE WITH GRANT OPTION").await,
            "{sql}"
        );
        for right in [Right::Ownership, Right::Drop] {
            let said = write(&right, &Securable::Schema(schema.clone()));
            let sql = run(&mut conn, &account, said).await;
            assert!(owns_schema(&mut conn, schema, &account).await, "{sql}");
            conn.execute(&format!(
                "ALTER SCHEMA {} OWNER TO CURRENT_USER",
                quoted(schema)
            ))
            .await
            .unwrap();
        }
    }
    clear(&mut conn, &schemas, &account).await;
}

#[tokio::test]
#[ignore = "needs live PostgreSQL 16 and 18; set PBPS_TEST_PG_DB and PBPS_TEST_PG_OLD_DB"]
async fn every_statement_form_runs_and_names_its_object_on_16_and_18() {
    let old = std::env::var("PBPS_TEST_PG_OLD_DB").expect("the PostgreSQL 16 fixture");
    let current = std::env::var("PBPS_TEST_PG_DB").expect("the PostgreSQL 18 fixture");
    measure(&old).await;
    measure(&current).await;
}
