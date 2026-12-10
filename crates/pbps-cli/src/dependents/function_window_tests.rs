#![cfg(test)]
//! What a plan adds that calls a function it creates waits for that create
//! (DEC-1959.3).
use crate::certified_fixture::FixtureEmission as _;

use super::*;
use pbps_model::ColumnChange;
use pbps_model::Module;
use pbps_model::ModuleChange;
use pbps_model::RoleChange;

fn routine(name: &str, definition: &str, kind: ModuleKind) -> Change {
    Change::Module(ModuleChange::CreateModule {
        id: name.parse().unwrap(),
        module: Box::new(Module {
            kind,
            description: None,
            definition: definition.into(),
            options: Default::default(),
        }),
    })
}

#[test]
fn function_windows_hold_callers_and_readers_for_32_uid_seeds_and_name_cycles() {
    use pbps_model::{AddedRole, Column, Provenance, Uid, UidKind};
    for salt in 0..32 {
        for case in ["called", "comment", "cycle"] {
            let mut column = Column::new("integer".parse().unwrap());
            column.value_source = ValueSource::Default(
                if case == "comment" {
                    "1 /* app.f() */"
                } else {
                    "app.f()"
                }
                .into(),
            );
            let role = |name: &str| {
                Change::Role(RoleChange::CreateRole {
                    uid: Uid::derived(UidKind::Role, name, salt),
                    name: name.into(),
                })
            };
            let mut cs = ChangeSet {
                changes: vec![
                    role("prefix"),
                    Change::Column(ColumnChange::AddColumn {
                        uid: Uid::derived(UidKind::Column, "app.t.g", salt),
                        table: TableName::new("app", "t"),
                        name: "g".into(),
                        column: Box::new(column),
                    }),
                    routine("app.free_a", "SELECT 1 AS n", ModuleKind::View),
                    routine("app.reader", "SELECT * FROM app.t", ModuleKind::View),
                    routine("app.declared", "SELECT 1 AS n", ModuleKind::View),
                    routine(
                        "app.literal",
                        "SELECT 'app.reader'::regclass AS n",
                        ModuleKind::View,
                    ),
                    routine(
                        "app.f()",
                        if case == "cycle" {
                            "() RETURNS integer LANGUAGE sql IMMUTABLE AS $$ SELECT g FROM app.t $$"
                        } else {
                            "() RETURNS integer LANGUAGE sql IMMUTABLE RETURN 7"
                        },
                        ModuleKind::Function,
                    ),
                    routine("app.free_b", "SELECT 2 AS n", ModuleKind::View),
                    routine(
                        "app.last()",
                        "() RETURNS integer LANGUAGE sql IMMUTABLE RETURN 9",
                        ModuleKind::Function,
                    ),
                    role("suffix"),
                ]
                .into_iter()
                .map(PlannedChange::new)
                .collect(),
            };
            cs.changes[0].provenance = Some(Provenance {
                rule: "original",
                role: AddedRole::Restoration,
                source: "original payload".into(),
                reason: "must travel intact".into(),
            });
            let before = cs.clone();
            let deps: ModuleDeps = [(
                "app.declared".parse().unwrap(),
                ["app.reader".parse().unwrap()].into(),
            )]
            .into();
            let result =
                super::test_adapters::after_their_functions(&mut cs, &deps, &Partitions::default());
            if case == "cycle" {
                let why = result.unwrap_err();
                assert!(
                    why.contains("app.t.g") && why.contains("app.f()") && why.contains("two plans"),
                    "{why}"
                );
                assert_eq!(cs, before);
            } else if case == "comment" {
                assert_eq!(result, Ok(0));
                assert_eq!(cs, before);
            } else {
                assert_eq!(result, Ok(1));
                assert_eq!(cs.changes.first(), before.changes.first());
                assert_eq!(cs.changes.last(), before.changes.last());
                assert_eq!(cs.changes[0].provenance, before.changes[0].provenance);
                let at = |name: &str| {
                    cs.changes
                        .iter()
                        .position(|p| {
                            p.change
                                .module_id()
                                .is_some_and(|id| id.raw().to_string() == name)
                        })
                        .unwrap()
                };
                let column = cs
                    .changes
                    .iter()
                    .position(|p| {
                        matches!(p.change, Change::Column(ColumnChange::AddColumn { .. }))
                    })
                    .unwrap();
                assert!(at("app.f()") < column && column < at("app.reader"));
                assert!(
                    at("app.reader") < at("app.declared") && at("app.reader") < at("app.literal")
                );
                assert!(at("app.free_a") < at("app.free_b") && at("app.free_b") < at("app.last()"));
            }
        }
    }
}

#[tokio::test]
#[ignore = "requires the pinned PostgreSQL servers"]
async fn callable_columns_precede_their_readers_and_real_cycles_are_refused_on_both_servers() {
    use pbps_db::{Conn, Driver};
    use pbps_model::{Column, Uid, UidKind};
    for variable in ["PBPS_TEST_PG_DB", "PBPS_TEST_PG_OLD_DB"] {
        let server = std::env::var(variable).expect("both PostgreSQL endpoints are required");
        let database = format!("pbps_s7_column_{:016x}", rand::random::<u64>());
        let mut admin = Conn::connect(Driver::Postgres, &server).await.unwrap();
        admin
            .execute(&format!("CREATE DATABASE {database} TEMPLATE template0"))
            .await
            .unwrap();
        let result: anyhow::Result<()> = async {
            let mut conn = Conn::connect(Driver::Postgres, &format!("{server} dbname={database}")).await?;
            conn.execute("CREATE SCHEMA app; CREATE TABLE app.t (id integer); INSERT INTO app.t VALUES (1)").await?;
            let column = |name: &str, expression: &str| {
                let mut column = Column::new("integer".parse().unwrap());
                column.value_source = ValueSource::Default(expression.into());
                Change::Column(ColumnChange::AddColumn { uid: Uid::derived(UidKind::Column, name, 0), table: TableName::new("app", "t"), name: name.into(), column: Box::new(column) })
            };
            let mut cs = ChangeSet { changes: vec![
                column("g", "app.f()"),
                routine("app.reader", "SELECT * FROM app.t", ModuleKind::View),
                routine("app.consumer", "SELECT g FROM app.reader", ModuleKind::View),
                routine("app.free", "SELECT 9 AS n", ModuleKind::View),
                routine("app.f()", "() RETURNS integer LANGUAGE sql IMMUTABLE RETURN 7", ModuleKind::Function),
            ].into_iter().map(PlannedChange::new).collect() };
            assert_eq!(super::test_adapters::after_their_functions(&mut cs, &ModuleDeps::new(), &Partitions::default()), Ok(1));
            let pg = pbps_pg::Postgres::new();
            for p in &cs.changes {
                for sql in pg.fixture_emit(&p.change, p.strategy)? { conn.execute(&sql.sql).await?; }
            }
            let rows = conn.query("SELECT g FROM app.consumer").await?;
            assert_eq!(rows[0].try_get::<i32>("g")?, Some(7));
            let mut cycle = ChangeSet { changes: vec![
                column("h", "app.cycle()"),
                routine("app.cycle()", "() RETURNS integer LANGUAGE sql IMMUTABLE AS $$ SELECT h FROM app.t $$", ModuleKind::Function),
            ].into_iter().map(PlannedChange::new).collect() };
            let why = super::test_adapters::after_their_functions(&mut cycle, &ModuleDeps::new(), &Partitions::default()).unwrap_err();
            assert!(why.contains("app.t.h") && why.contains("app.cycle()"), "{why}");
            // Measure both directions: neither CREATE FUNCTION before its
            // column nor ADD COLUMN before its function can execute.
            conn.execute("BEGIN").await?;
            assert!(conn.execute("CREATE FUNCTION app.cycle() RETURNS integer LANGUAGE sql IMMUTABLE AS $$ SELECT h FROM app.t $$").await.is_err());
            conn.execute("ROLLBACK").await?;
            conn.execute("BEGIN").await?;
            assert!(conn.execute("ALTER TABLE app.t ADD COLUMN h integer DEFAULT app.cycle()").await.is_err());
            conn.execute("ROLLBACK").await?;
            Ok(())
        }.await;
        admin
            .execute(&format!("DROP DATABASE {database} WITH (FORCE)"))
            .await
            .unwrap();
        result.unwrap();
    }
}
