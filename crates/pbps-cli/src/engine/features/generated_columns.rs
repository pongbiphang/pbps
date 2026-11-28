//! Connected generated-column and partitioned exclusion checks (DEC-2798.21).

use std::collections::BTreeMap;

use pbps_cli::resolver::server::PlanningDialect;
use pbps_db::Conn;
use pbps_model::{Change, ChangeSet, IdsFile};

use super::Features;
use crate::engine::apply_session::sqlite::{has_change, refuse_if};
use crate::engine::{ConnectedCheck, changed_column, plan_session, unreleased};

/// Whether engine `E` has this check. An engine that only says why it has
/// nothing to check, or refuses the input, does not.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) const fn is_present<E: Features>() -> bool {
    <E::GeneratedColumns as Feature<E>>::PRESENT
}

/// Connected checks for generated columns and partitioned exclusions.
#[allow(async_fn_in_trait)]
pub(crate) trait Feature<E: crate::emission::Engine + PlanningDialect> {
    const PRESENT: bool;

    /// What a plan over generated columns needs of this server and of the
    /// columns already there, asked before anything is written (DEC-1168.1,
    /// DEC-2448.6).
    ///
    /// `SET EXPRESSION` is PostgreSQL 17's; on 16 a plan that changes an
    /// expression is refused by name, never turned into a drop and re-add that
    /// would take the column's dependents and its place with it. And a column a
    /// live generated column is computed from cannot be retyped, nor dropped
    /// without `CASCADE` (measured on 16, 17 and 18), so a plan that retypes or
    /// drops one is refused here rather than by the engine halfway through. Two
    /// things release it: the same plan dropping the generated column, or an
    /// earlier change in the plan to the generated column's expression whose text
    /// does not name the input (DEC-1316.1).
    async fn generation_support(
        dialect: &E,
        conn: &mut Conn,
        changes: &ChangeSet,
        ids: &IdsFile,
    ) -> anyhow::Result<ConnectedCheck>;
}

/// Dispatches [`Feature::generation_support`] from a concrete `dialect` value.
pub(crate) async fn generation_support<E: Features>(
    dialect: &E,
    conn: &mut Conn,
    changes: &ChangeSet,
    ids: &IdsFile,
) -> anyhow::Result<ConnectedCheck> {
    E::GeneratedColumns::generation_support(dialect, conn, changes, ids).await
}

/// Zero-size marker for engines without the connected generated-column check.
#[allow(dead_code, reason = "available for engines that use the shared answer")]
pub(crate) struct Absent;

impl Absent {
    #[cfg_attr(
        not(test),
        allow(dead_code, reason = "no shipped engine names `Absent` here")
    )]
    pub(in crate::engine) fn check(
        engine: &'static str,
        changes: &ChangeSet,
    ) -> anyhow::Result<ConnectedCheck> {
        anyhow::ensure!(
            !changes.changes.iter().any(|p| matches!(
                &p.change,
                pbps_model::Change::Column(pbps_model::ColumnChange::AlterColumnExpression { .. })
            ) || crate::row_security::column_edit(&p.change)
                .is_some()),
            "{engine} has no step that checks the generated-column changes a plan makes"
        );
        Ok(plan_session::defaults::not_applicable(
            engine,
            "generation_support",
            "the plan changes no column a generated column could read",
        ))
    }
}

impl<E: crate::emission::Engine + PlanningDialect> Feature<E> for Absent {
    const PRESENT: bool = false;

    async fn generation_support(
        _dialect: &E,
        _conn: &mut Conn,
        changes: &ChangeSet,
        _ids: &IdsFile,
    ) -> anyhow::Result<ConnectedCheck> {
        Self::check(E::NAME, changes)
    }
}

/// PostgreSQL's connected generated-column and partitioned exclusion checks.
pub(crate) struct Postgres;

impl Feature<pbps_pg::Postgres> for Postgres {
    const PRESENT: bool = true;

    async fn generation_support(
        _dialect: &pbps_pg::Postgres,
        conn: &mut Conn,
        changes: &ChangeSet,
        ids: &IdsFile,
    ) -> anyhow::Result<ConnectedCheck> {
        let mut problems = Vec::new();
        let expressions: Vec<&pbps_model::ColumnRef> = changes
            .changes
            .iter()
            .filter_map(|p| {
                if let pbps_model::Change::Column(
                    pbps_model::ColumnChange::AlterColumnExpression { column, .. },
                ) = &p.change
                {
                    Some(column)
                } else {
                    None
                }
            })
            .collect();
        let version = pbps_pg::roles::server_version_num(conn).await?;
        if !expressions.is_empty() && version < pbps_pg::generated::SET_EXPRESSION_ARRIVED_IN {
            for column in &expressions {
                problems.push(format!(
                    "{column}: changing a generated column's expression needs PostgreSQL 17 or \
                     later (`SET EXPRESSION`), and this server is {version}",
                    column = column.shown()
                ));
            }
        }
        // An exclusion added to a partitioned table needs PostgreSQL 18 (DEC-2448.6).
        let adding: std::collections::BTreeSet<pbps_model::TableName> = changes
            .changes
            .iter()
            .filter_map(|p| {
                if let pbps_model::Change::Constraint(
                    pbps_model::ConstraintChange::SetExclusion {
                        table, to: Some(_), ..
                    },
                ) = &p.change
                {
                    Some(table.clone())
                } else {
                    None
                }
            })
            .collect();
        if !adding.is_empty() && version < pbps_pg::partitioned_exclusion::ARRIVED_IN {
            // The catalog holds a renamed table under its old name, and a replaced one
            // as the table the plan drops, so the names are resolved first.
            let renames: Vec<(pbps_model::TableName, pbps_model::TableName)> = changes
                .changes
                .iter()
                .filter_map(|p| {
                    if let pbps_model::Change::Table(pbps_model::TableChange::RenameTable {
                        from,
                        to,
                        ..
                    }) = &p.change
                    {
                        Some((from.clone(), to.clone()))
                    } else {
                        None
                    }
                })
                .collect();
            let created: BTreeMap<pbps_model::TableName, bool> = changes
                .changes
                .iter()
                .filter_map(|p| {
                    if let pbps_model::Change::Table(pbps_model::TableChange::CreateTable {
                        name,
                        table,
                        ..
                    }) = &p.change
                    {
                        Some((name.clone(), table.partition_by.is_some()))
                    } else {
                        None
                    }
                })
                .collect();
            let asked = pbps_pg::partitioned_exclusion::asked(&adding, &renames, &created);
            let standing =
                pbps_pg::partitioned_exclusion::standing_partitioned(conn, &asked).await?;
            let partitioned =
                pbps_pg::partitioned_exclusion::partitioned(&standing, &renames, &created);
            problems.extend(pbps_pg::partitioned_exclusion::unsupported(
                version,
                &adding,
                &partitioned,
            ));
        }
        // A rebuild builds a parent's exclusion as a part of its own kind, and the parent is
        // partitioned by construction, so the version rule applies to it without a catalog read.
        let rebuilt = pbps_pg::partitioned_exclusion::rebuilt_parents(&changes.changes, |uid| {
            ids.tables.get(uid).cloned()
        });
        problems.extend(pbps_pg::partitioned_exclusion::unsupported(
            version, &rebuilt, &rebuilt,
        ));
        let names = pbps_model::plan_names::PlanNames::of(&changes.changes, ids)?;
        let mut dependences = BTreeMap::new();
        for p in &changes.changes {
            if let Some((table, ..)) = changed_column(&names, &p.change)
                && let std::collections::btree_map::Entry::Vacant(e) = dependences.entry(table)
            {
                let found = pbps_pg::generated::dependences(conn, e.key()).await?;
                e.insert(found);
            }
        }
        problems.extend(unreleased(changes, &names, &dependences));
        if !problems.is_empty() {
            anyhow::bail!("generation_support (PostgreSQL): {}", problems.join("\n"));
        }
        Ok(ConnectedCheck {
            name: "generation_support",
            engine: "PostgreSQL",
            status: "passed",
            message: format!(
                "PostgreSQL server_version_num {version}: every generated-column change this plan \
                 makes has an in-place form here, no column it retypes or drops is one a live \
                 generated column still reads at that point, and every exclusion it adds to a \
                 partitioned table is one this server has"
            ),
        })
    }
}

/// This model holds generated columns for PostgreSQL only.
pub(crate) struct Mssql;

impl Feature<pbps_mssql::Mssql> for Mssql {
    const PRESENT: bool = false;

    async fn generation_support(
        _dialect: &pbps_mssql::Mssql,
        _conn: &mut Conn,
        _changes: &ChangeSet,
        _ids: &IdsFile,
    ) -> anyhow::Result<ConnectedCheck> {
        Ok(ConnectedCheck {
            name: "generation_support",
            engine: "SQL Server",
            status: "not_applicable",
            message: "this model holds generated columns for PostgreSQL only".to_owned(),
        })
    }
}

/// SQLite's generated-column and exclusion refusals.
pub(crate) struct Sqlite;

impl Feature<pbps_sqlite::dialect::Sqlite> for Sqlite {
    const PRESENT: bool = false;

    async fn generation_support(
        _dialect: &pbps_sqlite::dialect::Sqlite,
        _conn: &mut Conn,
        changes: &ChangeSet,
        _ids: &IdsFile,
    ) -> anyhow::Result<ConnectedCheck> {
        let generated = has_change(changes, |c| {
            matches!(
                c,
                Change::Column(pbps_model::ColumnChange::AlterColumnExpression { .. })
            ) || matches!(
                c,
                Change::Column(pbps_model::ColumnChange::AddColumn { column, .. })
                    if matches!(column.value_source, pbps_model::ValueSource::Generated(_))
            ) || matches!(
                c,
                Change::Table(pbps_model::TableChange::CreateTable { table, .. })
                    if table
                        .columns
                        .values()
                        .any(|col| matches!(col.value_source, pbps_model::ValueSource::Generated(_)))
            )
        });
        refuse_if(generated, "SQLite does not support generated columns yet")?;
        let exclusion = has_change(changes, |c| {
            matches!(
                c,
                Change::Constraint(pbps_model::ConstraintChange::SetExclusion { .. })
            )
        });
        refuse_if(exclusion, "SQLite does not support exclusion constraints")?;
        Ok(plan_session::defaults::not_applicable(
            "SQLite",
            "generation_support",
            "generated columns are not supported on SQLite yet",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::plan_session::sqlite::test_support::{TempDb, now};
    use pbps_config::DialectName;
    use pbps_model::{ColumnChange, PlannedChange, TableName, Uid, UidKind};

    const fn present_of<E: Features>(_: &E) -> bool {
        is_present::<E>()
    }

    #[test]
    fn only_postgres_has_the_generated_columns_check() {
        assert!(is_present::<pbps_pg::Postgres>());
        assert!(!is_present::<pbps_mssql::Mssql>());
        assert!(!is_present::<pbps_sqlite::dialect::Sqlite>());

        for &dialect in DialectName::ALL {
            let present =
                pbps_cli::with_plan_dialect!(crate::dialect_for(dialect), |d| { present_of(&d) });
            match dialect {
                DialectName::Postgres => {
                    assert!(present, "PostgreSQL must implement generated_columns")
                }
                DialectName::Mssql => {
                    assert!(!present, "SQL Server only says why it has nothing to check")
                }
                DialectName::Sqlite => {
                    assert!(!present, "SQLite only says why it has nothing to check")
                }
            }
        }
    }

    #[test]
    fn absent_default_reports_no_generated_column_work_on_an_empty_plan() {
        let (_tmp, mut conn) = TempDb::create();
        let changes = ChangeSet::default();
        let ids = IdsFile::default();
        let row = now(<Absent as Feature<pbps_mssql::Mssql>>::generation_support(
            &pbps_mssql::Mssql,
            &mut conn,
            &changes,
            &ids,
        ))
        .expect("no generated-column work");
        assert_eq!(row.name, "generation_support");
        assert_eq!(row.status, "not_applicable");
        assert_eq!(row.engine, "SQL Server");
        assert_eq!(
            row.message,
            "SQL Server has no step for this check: the plan changes no column a generated column could read"
        );
    }

    #[test]
    fn absent_default_refuses_a_generated_expression_edit_or_column_retype_naming_the_engine() {
        let (_tmp, mut conn) = TempDb::create();
        let dialect = pbps_sqlite::dialect::Sqlite::default();
        let table = TableName::new("main", "t");
        for change in [
            ColumnChange::AlterColumnExpression {
                uid: Uid::derived(UidKind::Column, "main.t.g", 0),
                column: table.column("g"),
                from: "a".into(),
                to: "b".into(),
            },
            ColumnChange::AlterColumnType {
                uid: Uid::derived(UidKind::Column, "main.t.a", 0),
                column: table.column("a"),
                from: "integer".parse().unwrap(),
                to: "bigint".parse().unwrap(),
                from_nullable: true,
                to_nullable: true,
                from_collation: None,
                to_collation: None,
                through_external_partitions: false,
                using: None,
            },
        ] {
            let changes = ChangeSet {
                changes: vec![PlannedChange::new(Change::Column(change))],
            };
            let error = now(
                <Absent as Feature<pbps_sqlite::dialect::Sqlite>>::generation_support(
                    &dialect,
                    &mut conn,
                    &changes,
                    &IdsFile::default(),
                ),
            )
            .expect_err("the default must refuse an unchecked column edit");
            assert_eq!(
                error.to_string(),
                "SQLite has no step that checks the generated-column changes a plan makes"
            );
        }
    }

    #[test]
    fn sql_server_reports_generated_columns_are_postgresql_only() {
        let (_tmp, mut conn) = TempDb::create();
        let row = now(generation_support(
            &pbps_mssql::Mssql,
            &mut conn,
            &ChangeSet::default(),
            &IdsFile::default(),
        ))
        .expect("SQL Server support row");
        assert_eq!(row.name, "generation_support");
        assert_eq!(row.engine, "SQL Server");
        assert_eq!(row.status, "not_applicable");
        assert_eq!(
            row.message,
            "this model holds generated columns for PostgreSQL only"
        );
    }

    #[test]
    fn sqlite_reports_generated_columns_are_unsupported_and_refuses_an_expression_edit() {
        let (_tmp, mut conn) = TempDb::create();
        let dialect = pbps_sqlite::dialect::Sqlite::default();
        let ids = IdsFile::default();
        let row = now(generation_support(
            &dialect,
            &mut conn,
            &ChangeSet::default(),
            &ids,
        ))
        .expect("SQLite support row");
        assert_eq!(row.name, "generation_support");
        assert_eq!(row.engine, "SQLite");
        assert_eq!(row.status, "not_applicable");
        assert_eq!(
            row.message,
            "SQLite has no step for this check: generated columns are not supported on SQLite yet"
        );

        let changed = ChangeSet {
            changes: vec![PlannedChange::new(Change::Column(
                ColumnChange::AlterColumnExpression {
                    uid: Uid::derived(UidKind::Column, "main.t.g", 0),
                    column: TableName::new("main", "t").column("g"),
                    from: "a".into(),
                    to: "b".into(),
                },
            ))],
        };
        let error = now(generation_support(&dialect, &mut conn, &changed, &ids))
            .expect_err("SQLite must refuse an expression edit");
        assert_eq!(
            error.to_string(),
            "SQLite does not support generated columns yet"
        );
    }
}
