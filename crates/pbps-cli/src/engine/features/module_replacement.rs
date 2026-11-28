//! Connected module replacement checks (DEC-2798.21).

use pbps_cli::resolver::server::PlanningDialect;
use pbps_db::Conn;
use pbps_model::ChangeSet;

use super::Features;
use crate::engine::{ConnectedCheck, plan_session, rebuilt_modules};

/// Whether engine `E` has this check. An engine that only says why it has
/// nothing to check, or refuses the input, does not.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) const fn is_present<E: Features>() -> bool {
    <E::ModuleReplacement as Feature<E>>::PRESENT
}

/// Checking the catalog state a module replacement would lose.
#[allow(async_fn_in_trait)]
pub(crate) trait Feature<E: crate::emission::Engine + PlanningDialect> {
    const PRESENT: bool;

    /// Called inside the transaction before the DROP and after the CREATE of
    /// a rebuilt module.
    async fn check_module_rebuilds(
        dialect: &E,
        conn: &mut Conn,
        changes: &ChangeSet,
        after: bool,
    ) -> anyhow::Result<ConnectedCheck>;
}

/// Dispatches [`Feature::check_module_rebuilds`] from a concrete `dialect` value.
pub(crate) async fn check_module_rebuilds<E: Features>(
    dialect: &E,
    conn: &mut Conn,
    changes: &ChangeSet,
    after: bool,
) -> anyhow::Result<ConnectedCheck> {
    E::ModuleReplacement::check_module_rebuilds(dialect, conn, changes, after).await
}

/// Zero-size marker for engines without the connected module replacement check.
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
            rebuilt_modules(changes).is_empty(),
            "{engine} has no step that checks the catalog state a module rebuild cannot preserve"
        );
        Ok(plan_session::defaults::not_applicable(
            engine,
            "before_a_rebuild",
            "the plan rebuilds no module",
        ))
    }
}

impl<E: crate::emission::Engine + PlanningDialect> Feature<E> for Absent {
    const PRESENT: bool = false;

    async fn check_module_rebuilds(
        _dialect: &E,
        _conn: &mut Conn,
        changes: &ChangeSet,
        _after: bool,
    ) -> anyhow::Result<ConnectedCheck> {
        Self::check(E::NAME, changes)
    }
}

/// PostgreSQL's catalog check for replaced modules.
pub(crate) struct Postgres;

impl Feature<pbps_pg::Postgres> for Postgres {
    const PRESENT: bool = true;

    async fn check_module_rebuilds(
        _dialect: &pbps_pg::Postgres,
        conn: &mut Conn,
        changes: &ChangeSet,
        after: bool,
    ) -> anyhow::Result<ConnectedCheck> {
        let rebuilt = rebuilt_modules(changes);
        for (id, (before_kind, after_kind)) in &rebuilt {
            let found = pbps_pg::modules::before_a_rebuild(
                conn,
                id,
                if after { *after_kind } else { *before_kind },
                changes,
            )
            .await?;
            if let Some(reason) = found.refusal() {
                anyhow::bail!("before_a_rebuild (PostgreSQL): {reason}");
            }
            if !after && let pbps_pg::modules::Serialized::Not(reason) = found.serialized {
                eprintln!("warning: {id}: {reason}", id = id.shown());
            }
        }
        Ok(ConnectedCheck {
            name: "before_a_rebuild",
            engine: "PostgreSQL",
            status: "passed",
            message: format!(
                "{} module rebuild(s) checked for catalog state a replacement cannot preserve",
                rebuilt.len()
            ),
        })
    }
}

/// SQL Server's `CREATE OR ALTER` retains module state, so the PostgreSQL
/// drop and recreate check has nothing to ask.
pub(crate) struct Mssql;

impl Feature<pbps_mssql::Mssql> for Mssql {
    const PRESENT: bool = false;

    async fn check_module_rebuilds(
        _dialect: &pbps_mssql::Mssql,
        _conn: &mut Conn,
        _changes: &ChangeSet,
        _after: bool,
    ) -> anyhow::Result<ConnectedCheck> {
        Ok(ConnectedCheck {
            name: "before_a_rebuild",
            engine: "SQL Server",
            status: "not_applicable",
            message: "SQL Server uses CREATE OR ALTER to retain module state; the PostgreSQL drop/recreate check does not apply".into(),
        })
    }
}

/// SQLite's answer for plain view replacement.
pub(crate) struct Sqlite;

impl Feature<pbps_sqlite::dialect::Sqlite> for Sqlite {
    const PRESENT: bool = false;

    async fn check_module_rebuilds(
        _dialect: &pbps_sqlite::dialect::Sqlite,
        _conn: &mut Conn,
        _changes: &ChangeSet,
        _after: bool,
    ) -> anyhow::Result<ConnectedCheck> {
        Ok(plan_session::defaults::not_applicable(
            "SQLite",
            "before_a_rebuild",
            "SQLite has no grants or module options for a view replacement to lose",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::plan_session::sqlite::test_support::{TempDb, now};
    use pbps_config::DialectName;
    use pbps_model::{
        Change, Module, ModuleChange, ModuleId, ModuleKind, PlannedChange, TableName,
    };

    const fn present_of<E: Features>(_: &E) -> bool {
        is_present::<E>()
    }

    #[test]
    fn only_postgres_has_the_module_replacement_check() {
        assert!(is_present::<pbps_pg::Postgres>());
        assert!(!is_present::<pbps_mssql::Mssql>());
        assert!(!is_present::<pbps_sqlite::dialect::Sqlite>());

        for &dialect in DialectName::ALL {
            let present =
                pbps_cli::with_plan_dialect!(crate::dialect_for(dialect), |d| { present_of(&d) });
            match dialect {
                DialectName::Postgres => {
                    assert!(present, "PostgreSQL must implement module_replacement")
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

    fn replace_view() -> ChangeSet {
        ChangeSet {
            changes: vec![PlannedChange::new(Change::Module(
                ModuleChange::AlterModule {
                    id: ModuleId::Named(TableName::new("main", "v")),
                    module: Box::new(Module {
                        kind: ModuleKind::View,
                        description: None,
                        definition: "SELECT 1".into(),
                        options: Default::default(),
                    }),
                },
            ))],
        }
    }

    #[test]
    fn absent_default_reports_no_module_rebuild_work_on_an_empty_plan() {
        let (_tmp, mut conn) = TempDb::create();
        let row = now(
            <Absent as Feature<pbps_mssql::Mssql>>::check_module_rebuilds(
                &pbps_mssql::Mssql,
                &mut conn,
                &ChangeSet::default(),
                false,
            ),
        )
        .expect("no modules to rebuild");
        assert_eq!(row.name, "before_a_rebuild");
        assert_eq!(row.status, "not_applicable");
        assert_eq!(row.engine, "SQL Server");
        assert_eq!(
            row.message,
            "SQL Server has no step for this check: the plan rebuilds no module"
        );
    }

    #[test]
    fn absent_default_refuses_an_unchecked_module_rebuild_naming_the_engine() {
        let (_tmp, mut conn) = TempDb::create();
        let error = now(
            <Absent as Feature<pbps_mssql::Mssql>>::check_module_rebuilds(
                &pbps_mssql::Mssql,
                &mut conn,
                &replace_view(),
                false,
            ),
        )
        .expect_err("the default must refuse an unchecked replacement");
        assert_eq!(
            error.to_string(),
            "SQL Server has no step that checks the catalog state a module rebuild cannot preserve"
        );
    }

    #[test]
    fn postgres_reports_zero_catalog_checks_for_an_empty_plan() {
        let (_tmp, mut conn) = TempDb::create();
        // With no rebuilds there is no catalog read.
        let row = now(check_module_rebuilds(
            &pbps_pg::Postgres::new(),
            &mut conn,
            &ChangeSet::default(),
            false,
        ))
        .expect("PostgreSQL replacement row");
        assert_eq!(row.name, "before_a_rebuild");
        assert_eq!(row.engine, "PostgreSQL");
        assert_eq!(row.status, "passed");
        assert_eq!(
            row.message,
            "0 module rebuild(s) checked for catalog state a replacement cannot preserve"
        );
    }

    #[test]
    fn sql_server_reports_that_create_or_alter_retains_module_state() {
        let (_tmp, mut conn) = TempDb::create();
        let changes = replace_view();
        for after in [false, true] {
            let row = now(check_module_rebuilds(
                &pbps_mssql::Mssql,
                &mut conn,
                &changes,
                after,
            ))
            .expect("SQL Server has no state to check");
            assert_eq!(row.name, "before_a_rebuild");
            assert_eq!(row.engine, "SQL Server");
            assert_eq!(row.status, "not_applicable");
            assert_eq!(
                row.message,
                "SQL Server uses CREATE OR ALTER to retain module state; the PostgreSQL drop/recreate check does not apply"
            );
        }
    }

    #[test]
    fn sqlite_reports_that_a_view_replacement_has_no_grants_or_module_options_to_lose() {
        let (_tmp, mut conn) = TempDb::create();
        let dialect = pbps_sqlite::dialect::Sqlite::default();
        let changes = replace_view();
        for after in [false, true] {
            let row = now(check_module_rebuilds(&dialect, &mut conn, &changes, after))
                .expect("SQLite has no state to check");
            assert_eq!(row.name, "before_a_rebuild");
            assert_eq!(row.engine, "SQLite");
            assert_eq!(row.status, "not_applicable");
            assert_eq!(
                row.message,
                "SQLite has no step for this check: SQLite has no grants or module options for a view replacement to lose"
            );
        }
    }
}
