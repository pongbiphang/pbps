#![cfg(test)]
//! The split of a new table's expression parts (DEC-1959.2).
use crate::certified_fixture::FixtureEmission as _;

use super::*;

fn schema() -> Schema {
    use pbps_model::*;
    let mut table = Table::default();
    table.columns.insert(
        "id".into(),
        Column::new("integer".parse().unwrap()).not_null(),
    );
    let mut value = Column::new("integer".parse().unwrap());
    value.value_source = ValueSource::Default("app.f(1)".into());
    table.columns.insert("v".into(), value);
    for (name, expression) in [
        ("ck_call", "app.f(id) > 0"),
        ("ck_comment", "id <> 0 /* app.f(id) */"),
    ] {
        table.checks.insert(
            name.into(),
            CheckConstraint {
                expression: expression.into(),
            },
        );
    }
    for (name, key, filter) in [
        ("ix_plain", IndexKey::Column("id".into()), None),
        (
            "ix_filter",
            IndexKey::Column("id".into()),
            Some("app.f(id) > 0".into()),
        ),
        (
            "ix_expression",
            IndexKey::Expression("app.f(id)".into()),
            None,
        ),
    ] {
        table.indexes.insert(
            name.into(),
            Index {
                columns: vec![IndexColumn {
                    key,
                    descending: false,
                    opclass: None,
                    collation: None,
                    opclass_parameters: Default::default(),
                }],
                include: Vec::new(),
                unique: false,
                filter,
                method: Default::default(),
                storage_parameters: Default::default(),
                filegroup: None,
            },
        );
    }
    let mut other = table.clone();
    other.indexes = other
        .indexes
        .into_iter()
        .map(|(name, index)| {
            // Fixture identity retains the original index bytes.
            (format!("{name}_b", name = name.raw()).into(), index)
        })
        .collect();
    Schema {
        tables: [
            (TableName::new("app", "a"), table),
            (TableName::new("app", "b"), other),
        ]
        .into(),
        modules: [(
            "app.f(integer)".parse().unwrap(),
            Module {
                kind: ModuleKind::Function,
                definition: "(integer) RETURNS integer LANGUAGE sql IMMUTABLE RETURN $1 * 2".into(),
                description: None,
                options: Default::default(),
            },
        )]
        .into(),
        ..Default::default()
    }
}

#[test]
fn split_parts_are_counted_marked_and_split_only_once_for_32_uid_seeds() {
    use pbps_model::*;
    for salt in 0..32 {
        for version in [None, Some(160_000), Some(170_000), Some(180_000)] {
            let mut schema = schema();
            let mut ids = super::generated_tests::identities(&schema);
            let dialect = version.map_or_else(pbps_pg::Postgres::new, |v| {
                pbps_pg::Postgres::new().with_server_version(v)
            });
            // Different UIDs must not become an accidental ordering key.
            ids.columns = ids
                .columns
                .into_values()
                .map(|name| {
                    (
                        Uid::derived(
                            UidKind::Column,
                            &(name.raw().to_string() + "-" + &salt.to_string()),
                            0,
                        ),
                        name,
                    )
                })
                .collect();
            let seeded = ids.clone();
            for variant in 0..4 {
                ids = seeded.clone();
                let mut cs = pbps_diff::diff(
                    pbps_diff::Side {
                        schema: &Schema::default(),
                        ids: &IdsFile::default(),
                    },
                    pbps_diff::Side {
                        schema: &schema,
                        ids: &ids,
                    },
                    &dialect,
                    &Hints::default(),
                )
                .unwrap()
                .changes()
                .clone();
                match variant {
                    0 => {}
                    // No UID means a callable default stays in CREATE.
                    1 => ids.columns.clear(),
                    // An in-place alteration without a rebuild has no old
                    // split obligation, even though its kind is Function.
                    2 => {
                        for p in &mut cs.changes {
                            if let Change::Module(ModuleChange::CreateModule { id, module }) =
                                &p.change
                            {
                                p.change = Change::Module(ModuleChange::AlterModule {
                                    id: id.clone(),
                                    module: module.clone(),
                                    edit: pbps_model::ModuleEdit::Rebuild,
                                    restate: Default::default(),
                                });
                            }
                        }
                    }
                    3 => cs.changes.reverse(),
                    _ => unreachable!(),
                }
                let count = super::test_adapters::split_new_tables(
                    &mut cs,
                    &[&ids],
                    &ModuleDeps::new(),
                    &dialect,
                )
                .unwrap();
                let once = cs.clone();
                assert_eq!(
                    super::test_adapters::split_new_tables(
                        &mut cs,
                        &[&ids],
                        &ModuleDeps::new(),
                        &dialect
                    ),
                    Ok(0)
                );
                assert_eq!(cs, once);
                if variant == 0 {
                    assert_eq!(count, 8);
                    let origins: Vec<_> = cs
                        .changes
                        .iter()
                        .filter_map(|p| p.provenance.as_ref())
                        .collect();
                    assert_eq!(origins.len(), 10);
                    assert!(origins.iter().all(
                        |p| p.role == AddedRole::SplitPart && p.rule == "new-table-expressions"
                    ));
                }
            }
            schema.modules.clear();
            let mut no_functions = ChangeSet {
                changes: schema
                    .tables
                    .into_iter()
                    .map(|(name, table)| {
                        PlannedChange::new(Change::Table(TableChange::CreateTable {
                            uid: Uid::derived(UidKind::Table, &name.raw().to_string(), salt),
                            name,
                            table: Box::new(table),
                            beside_default: None,
                            moves_at_most: None,
                        }))
                    })
                    .collect(),
            };
            let given = no_functions.clone();
            assert_eq!(
                super::test_adapters::split_new_tables(
                    &mut no_functions,
                    &[&ids],
                    &ModuleDeps::new(),
                    &dialect
                ),
                Ok(0)
            );
            assert_eq!(no_functions, given);
        }
    }
}

#[test]
fn split_parts_keep_raw_local_names_distinct_from_their_shown_lookalikes() {
    use pbps_model::*;
    const RAW: &str = "part\nline\\slash\u{200b}";
    const SHOWN: &str = r"part\nline\\slash\u{200b}";
    let mut schema = schema();
    schema.tables.retain(|name, _| name.name == "a");
    let table_name = TableName::new("app", "a");
    let table = schema.tables.get_mut(&table_name).unwrap();
    let check = table.checks.remove("ck_call").unwrap();
    table.checks.insert(RAW.into(), check);
    table.checks.insert(
        SHOWN.into(),
        CheckConstraint {
            expression: "id > 0".into(),
        },
    );
    let index = table.indexes.remove("ix_filter").unwrap();
    table.indexes.insert(RAW.into(), index);
    table
        .indexes
        .insert(SHOWN.into(), table.indexes["ix_plain"].clone());
    let ids = super::generated_tests::identities(&schema);
    let dialect = pbps_pg::Postgres::new();
    let changes = pbps_diff::diff(
        pbps_diff::Side {
            schema: &Schema::default(),
            ids: &IdsFile::default(),
        },
        pbps_diff::Side {
            schema: &schema,
            ids: &ids,
        },
        &dialect,
        &Hints::default(),
    )
    .unwrap();
    let mut changes = changes.changes().clone();
    super::test_adapters::split_new_tables(&mut changes, &[&ids], &ModuleDeps::new(), &dialect)
        .unwrap();
    assert!(
        changes
            .changes
            .iter()
            .any(|p| matches!(&p.change, Change::Constraint(ConstraintChange::AddCheck { name, .. }) if name.raw() == RAW))
    );
    assert!(
        changes
            .changes
            .iter()
            .any(|p| matches!(&p.change, Change::Index(IndexChange::AddIndex { name, .. }) if name.raw() == RAW))
    );
    let bare = changes
        .changes
        .iter()
        .find_map(|p| {
            if let Change::Table(TableChange::CreateTable { table, .. }) = &p.change {
                Some(table)
            } else {
                None
            }
        })
        .unwrap();
    assert!(bare.checks.contains_key(SHOWN));
    assert!(bare.indexes.contains_key(SHOWN));
    assert!(!bare.checks.contains_key(RAW));
    assert!(!bare.indexes.contains_key(RAW));
}

#[tokio::test]
#[ignore = "requires the pinned PostgreSQL servers"]
async fn expanded_table_checks_indexes_and_defaults_execute_on_both_servers() {
    use pbps_db::{Conn, Driver};
    for variable in ["PBPS_TEST_PG_DB", "PBPS_TEST_PG_OLD_DB"] {
        let server = std::env::var(variable).expect("both PostgreSQL endpoints are required");
        let database = format!("pbps_1959_{:016x}", rand::random::<u64>());
        let mut admin = Conn::connect(Driver::Postgres, &server).await.unwrap();
        admin
            .execute(&format!("CREATE DATABASE {database} TEMPLATE template0"))
            .await
            .unwrap();
        let result: anyhow::Result<()> = async {
            let mut conn =
                Conn::connect(Driver::Postgres, &format!("{server} dbname={database}")).await?;
            conn.execute("CREATE SCHEMA app").await?;
            let dialect = crate::engine::planning_dialect(&mut conn).await?;
            let schema = schema();
            let ids = super::generated_tests::identities(&schema);
            let cs = super::generated_tests::ordinary(&schema, &ids, &dialect)
                .map_err(anyhow::Error::msg)?;
            assert_eq!(
                cs.changes
                    .iter()
                    .filter_map(|p| p.provenance.as_ref())
                    .filter(|p| p.rule == "new-table-expressions")
                    .count(),
                10
            );
            conn.execute("BEGIN").await?;
            for p in &cs.changes {
                for statement in dialect.fixture_emit(&p.change, p.strategy)? {
                    conn.execute(&statement.sql).await?;
                }
            }
            for table in ["a", "b"] {
                conn.execute(&format!("INSERT INTO app.{table} (id) VALUES (3)"))
                    .await?;
                let rows = conn
                    .query(&format!("SELECT v FROM app.{table} WHERE id=3"))
                    .await?;
                assert_eq!(rows[0].try_get::<i32>("v")?, Some(2));
                let indexes = conn.query(&format!("SELECT count(*)::integer AS n FROM pg_catalog.pg_indexes WHERE schemaname='app' AND tablename='{table}'")).await?;
                assert_eq!(indexes[0].try_get::<i32>("n")?, Some(3));
                conn.execute("SAVEPOINT bad_insert").await?;
                assert!(
                    conn.execute(&format!("INSERT INTO app.{table} (id) VALUES (-1)"))
                        .await
                        .is_err()
                );
                conn.execute("ROLLBACK TO SAVEPOINT bad_insert").await?;
                let count = conn
                    .query(&format!("SELECT count(*)::integer AS n FROM app.{table}"))
                    .await?;
                assert_eq!(count[0].try_get::<i32>("n")?, Some(1));
            }
            conn.execute("COMMIT").await?;
            Ok(())
        }
        .await;
        admin
            .execute(&format!("DROP DATABASE {database} WITH (FORCE)"))
            .await
            .unwrap();
        result.unwrap();
    }
}
