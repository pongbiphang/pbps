//! Whether replacing a module loses its catalog state: the connected check
//! (DEC-2798.21), and the module replacement's part of the staging gate
//! (DEC-2798.38).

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

    /// Refuses a staged run of a plan that replaces a module whose catalog
    /// state would not last through the commits between its statements: the
    /// module replacement's part of the staging gate
    /// (`require_transactional_rebuilds`).
    fn require_transactional(dialect: &E, changes: &ChangeSet, staged: bool) -> anyhow::Result<()>;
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

/// Dispatches [`Feature::require_transactional`] from a concrete `dialect` value.
pub(crate) fn require_transactional<E: Features>(
    dialect: &E,
    changes: &ChangeSet,
    staged: bool,
) -> anyhow::Result<()> {
    E::ModuleReplacement::require_transactional(dialect, changes, staged)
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

    /// Refuses a staged module rebuild: nothing here keeps its catalog state.
    fn require_transactional(
        _dialect: &E,
        changes: &ChangeSet,
        staged: bool,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(
            !staged || rebuilt_modules(changes).is_empty(),
            "{} has no step that keeps a replaced module's catalog state across the \
             commits of a staged run; remove --staged and plan again",
            E::NAME
        );
        Ok(())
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

    /// PostgreSQL's module rebuild keeps its catalog state only inside the one
    /// transaction a staged run does not have (ADR-0009 §3).
    fn require_transactional(
        _dialect: &pbps_pg::Postgres,
        changes: &ChangeSet,
        staged: bool,
    ) -> anyhow::Result<()> {
        if staged && !rebuilt_modules(changes).is_empty() {
            anyhow::bail!(
                "PostgreSQL module rebuilds require a transaction to preserve their catalog state \
                 (ADR-0009 §3); remove --staged and plan again"
            );
        }
        Ok(())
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

    /// SQL Server keeps a replaced module's state with `CREATE OR ALTER`, so a
    /// staged run needs no transaction for it.
    fn require_transactional(
        _dialect: &pbps_mssql::Mssql,
        _changes: &ChangeSet,
        _staged: bool,
    ) -> anyhow::Result<()> {
        Ok(())
    }
}

/// SQLite's answer for plain view replacement.
pub(crate) struct Sqlite;

impl Sqlite {
    /// The first trigger the plan replaces: one it edits, or one it drops and
    /// creates again under the same name, which on SQLite is the whole database's.
    /// A renamed table gives its triggers other identities, so
    /// [`rebuilt_modules`], which pairs by identity, does not see them.
    fn replaced_trigger(changes: &ChangeSet) -> Option<&pbps_model::ModuleId> {
        use pbps_model::{Change, ModuleChange as MC, ModuleId, ModuleKind};
        let created = |name: &str| {
            changes.changes.iter().any(|p| {
                matches!(&p.change, Change::Module(MC::CreateModule {
                    id: ModuleId::Trigger { name: other, .. },
                    ..
                }) if pbps_sqlite::ident::same(other, name))
            })
        };
        changes.changes.iter().find_map(|p| {
            if let Change::Module(MC::AlterModule { id, module, .. }) = &p.change
                && module.kind == ModuleKind::Trigger
            {
                Some(id)
            } else if let Change::Module(MC::DropModule { id, .. }) = &p.change
                && let ModuleId::Trigger { name, .. } = id
                && created(name)
            {
                Some(id)
            } else {
                None
            }
        })
    }
}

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

    /// SQLite replaces a view or a trigger with `DROP` followed by `CREATE`
    /// rather than `CREATE OR ALTER`, so a staged run would leave it absent
    /// between two commits, while SQLite runs DDL in a transaction so an
    /// unstaged apply is atomic.
    fn require_transactional(
        _dialect: &pbps_sqlite::dialect::Sqlite,
        changes: &ChangeSet,
        staged: bool,
    ) -> anyhow::Result<()> {
        // First, so that the view's refusal never speaks of a trigger.
        if staged && let Some(id) = Self::replaced_trigger(changes) {
            anyhow::bail!(
                "SQLite replaces the trigger `{}` with DROP TRIGGER and CREATE TRIGGER, so a staged \
                 run would commit with the trigger absent, and writes would run without it; SQLite \
                 runs DDL in a transaction, so apply without --staged",
                id.shown()
            );
        }
        anyhow::ensure!(
            !staged || rebuilt_modules(changes).is_empty(),
            "SQLite replaces a view with DROP VIEW and CREATE VIEW, so a staged run would leave \
             the view absent between two commits; SQLite runs DDL in a transaction, so apply \
             without --staged"
        );
        Ok(())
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
                    edit: pbps_model::ModuleEdit::Replace,
                    restate: Default::default(),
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

    const POSTGRES_STAGED: &str = "PostgreSQL module rebuilds require a transaction to preserve their catalog state (ADR-0009 §3); remove --staged and plan again";
    const ABSENT_STAGED: &str = "SQL Server has no step that keeps a replaced module's catalog state across the commits of a staged run; remove --staged and plan again";
    const SQLITE_VIEW: &str = "SQLite replaces a view with DROP VIEW and CREATE VIEW, so a staged run would leave the view absent between two commits; SQLite runs DDL in a transaction, so apply without --staged";
    const SQLITE_TRIGGER: &str = "SQLite replaces the trigger `main.t.g` with DROP TRIGGER and CREATE TRIGGER, so a staged run would commit with the trigger absent, and writes would run without it; SQLite runs DDL in a transaction, so apply without --staged";

    fn changes(changes: impl IntoIterator<Item = Change>) -> ChangeSet {
        ChangeSet {
            changes: changes.into_iter().map(PlannedChange::new).collect(),
        }
    }

    fn view() -> ModuleId {
        ModuleId::Named(TableName::new("main", "v"))
    }

    fn trigger_on(table: &str) -> ModuleId {
        ModuleId::Trigger {
            on: TableName::new("main", table),
            name: "g".into(),
        }
    }

    fn dropped(id: ModuleId, kind: ModuleKind) -> Change {
        Change::Module(ModuleChange::DropModule { id, kind })
    }

    fn created(id: ModuleId, kind: ModuleKind) -> Change {
        Change::Module(ModuleChange::CreateModule {
            id,
            module: Box::new(Module {
                kind,
                description: None,
                definition: "SELECT 1".into(),
                options: Default::default(),
            }),
        })
    }

    /// Plans that replace no module: one dropped, one created, nothing.
    fn no_replacement() -> [ChangeSet; 3] {
        [
            changes([dropped(view(), ModuleKind::View)]),
            changes([created(view(), ModuleKind::View)]),
            ChangeSet::default(),
        ]
    }

    fn staged_refusal<E: Features>(dialect: &E, plan: &ChangeSet) -> String {
        require_transactional(dialect, plan, true)
            .expect_err("a staged replacement is refused")
            .to_string()
    }

    #[test]
    fn postgres_refuses_a_module_replacement_only_in_a_staged_run() {
        let postgres = pbps_pg::Postgres::new();
        let recreated = changes([
            dropped(view(), ModuleKind::View),
            created(view(), ModuleKind::View),
        ]);
        for plan in [replace_view(), recreated] {
            assert_eq!(staged_refusal(&postgres, &plan), POSTGRES_STAGED);
            require_transactional(&postgres, &plan, false).expect("unstaged");
        }
        for plan in no_replacement() {
            require_transactional(&postgres, &plan, true).expect("nothing replaced");
        }
    }

    #[test]
    fn sql_server_replaces_a_module_in_a_staged_run() {
        for staged in [false, true] {
            require_transactional(&pbps_mssql::Mssql, &replace_view(), staged)
                .expect("CREATE OR ALTER keeps the module's state");
        }
    }

    #[test]
    fn sqlite_refuses_a_staged_trigger_replacement_before_a_view_replacement() {
        let sqlite = pbps_sqlite::dialect::Sqlite::default();
        let remade = changes([
            dropped(trigger_on("t"), ModuleKind::Trigger),
            created(trigger_on("t"), ModuleKind::Trigger),
        ]);
        let mut both = replace_view();
        both.changes.extend(remade.changes.clone());
        for plan in [remade, both] {
            assert_eq!(staged_refusal(&sqlite, &plan), SQLITE_TRIGGER);
            require_transactional(&sqlite, &plan, false).expect("unstaged");
        }
        assert_eq!(staged_refusal(&sqlite, &replace_view()), SQLITE_VIEW);
        require_transactional(&sqlite, &replace_view(), false).expect("unstaged");
        for plan in no_replacement() {
            require_transactional(&sqlite, &plan, true).expect("nothing replaced");
        }
    }

    #[test]
    fn absent_refuses_a_staged_module_replacement_naming_the_engine() {
        let ask = |plan: &ChangeSet, staged| {
            <Absent as Feature<pbps_mssql::Mssql>>::require_transactional(
                &pbps_mssql::Mssql,
                plan,
                staged,
            )
        };
        let refused = ask(&replace_view(), true).expect_err("nothing keeps the state");
        assert_eq!(refused.to_string(), ABSENT_STAGED);
        ask(&replace_view(), false).expect("unstaged");
        for plan in no_replacement() {
            ask(&plan, true).expect("nothing replaced");
        }
    }
}
