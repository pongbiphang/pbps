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

/// A window whose column waits for `app.f()`, with two free views between
/// them: the schemas on both sides, their identities, and the plan.
fn free_window() -> (Schema, Schema, IdsFile, IdsFile, ChangeSet) {
    use pbps_model::{Column, Table};
    let function = "() RETURNS integer LANGUAGE sql IMMUTABLE RETURN 7";
    let t = TableName::new("app", "t");
    let mut table = Table::default();
    table
        .columns
        .insert("id".into(), Column::new("integer".parse().unwrap()));
    let mut before = Schema::default();
    before.tables.insert(t.clone(), table);
    let mut after = before.clone();
    let mut g = Column::new("integer".parse().unwrap());
    g.value_source = ValueSource::Default("app.f()".into());
    after
        .tables
        .get_mut(&t)
        .unwrap()
        .columns
        .insert("g".into(), g.clone());
    let modules = [
        ("app.free_a", "SELECT 1 AS n", ModuleKind::View),
        ("app.free_b", "SELECT 1 AS n", ModuleKind::View),
        ("app.f()", function, ModuleKind::Function),
    ];
    for (name, definition, kind) in modules {
        after.modules.insert(
            name.parse().unwrap(),
            Module {
                kind,
                description: None,
                definition: definition.into(),
                options: Default::default(),
            },
        );
    }
    let before_ids = super::generated_tests::identities(&before);
    let after_ids = super::generated_tests::identities(&after);
    let add = Change::Column(ColumnChange::AddColumn {
        uid: after_ids.column_uid(&t.column("g")).unwrap().clone(),
        table: t,
        name: "g".into(),
        column: Box::new(g),
    });
    let cs = ChangeSet {
        changes: std::iter::once(add)
            .chain(
                modules
                    .into_iter()
                    .map(|(name, definition, kind)| routine(name, definition, kind)),
            )
            .map(PlannedChange::new)
            .collect(),
    };
    (before, after, before_ids, after_ids, cs)
}

fn depends(pairs: &[(&str, &str)]) -> ModuleDeps {
    let mut deps = ModuleDeps::new();
    for (owner, provider) in pairs {
        deps.entry(owner.parse().unwrap())
            .or_default()
            .insert(provider.parse().unwrap());
    }
    deps
}

/// Two free steps of a function window keep their base order only because
/// nothing orders them: a declared `depends_on` between them is followed
/// either way, and the verifier accepts the order it gives (#3406). The
/// differ already orders modules by `depends_on` and refuses a cycle of them
/// (`DependsOnCycle`), so no `plan` reaches this pass with such an edge
/// pointing back; the pass is asked directly.
#[test]
fn a_declared_edge_between_free_steps_of_a_window_is_followed() {
    let (before, after, before_ids, after_ids, mut cs) = free_window();
    // `free_a` depends on `free_b`, which the base order puts after it.
    let deps = depends(&[("app.free_a", "app.free_b")]);
    assert_eq!(
        super::test_adapters::after_their_functions(&mut cs, &deps, &Partitions::default()),
        Ok(1)
    );
    let names: Vec<String> = cs
        .changes
        .iter()
        .map(|p| {
            p.change
                .module_id()
                .map_or_else(|| "app.t.g".to_owned(), |id| id.raw().to_string())
        })
        .collect();
    assert_eq!(names, ["app.free_b", "app.free_a", "app.f()", "app.t.g"]);
    // Debug assertions alone, as at the schedule's own call: `pbps-diff` is
    // compiled without its `cfg(test)` here, so a release test build has no
    // verifier to call. The expected order above is asserted in every build.
    #[cfg(not(debug_assertions))]
    let _ = (&before, &after, &before_ids, &after_ids);
    #[cfg(debug_assertions)]
    pbps_diff::order::shadow::observe_scheduled(
        pbps_diff::Side {
            schema: &before,
            ids: &before_ids,
        },
        pbps_diff::Side {
            schema: &after,
            ids: &after_ids,
        },
        &pbps_pg::Postgres::new(),
        &deps,
        &cs,
        pbps_diff::order::shadow::Stage::Final,
        None,
        &Default::default(),
    )
    .expect("the verifier reads the plan");
}

/// Negative: two free steps that each declare the other are still a cycle,
/// refused by their names, and the plan is left as it was. `plan` never gets
/// here, since the differ refuses the `depends_on` cycle first.
#[test]
fn a_cycle_between_free_steps_of_a_window_is_still_refused_by_name() {
    let (.., mut cs) = free_window();
    let given = cs.clone();
    let both = depends(&[("app.free_a", "app.free_b"), ("app.free_b", "app.free_a")]);
    let why = super::test_adapters::after_their_functions(&mut cs, &both, &Partitions::default())
        .unwrap_err();
    assert!(
        why.contains("app.free_a") && why.contains("app.free_b") && !why.contains("app.t.g"),
        "{why}"
    );
    assert_eq!(cs, given);
}
