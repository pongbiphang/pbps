//! Whether replacing a module loses its catalog state: the connected check
//! (DEC-2798.21), and the module replacement's part of the staging gate
//! (DEC-2798.38).

use std::collections::BTreeMap;

use pbps_cli::resolver::server::PlanningDialect;
use pbps_db::Conn;
use pbps_model::{Change, ChangeSet, Module, ModuleChange, ModuleId, ModuleRestate};

use pbps_model::Schema;

use super::Features;
use crate::engine::{ConnectedCheck, plan_session, rebuilt_modules};
use crate::rehearsal::connected::{self, Recorded};

/// What a connected plan proved about the modules it edits (#3438).
#[derive(Debug, Default)]
pub(crate) struct Proven {
    /// The modules to replace where they stand, each with what the replace
    /// writes again.
    pub(crate) replaceable: BTreeMap<ModuleId, ModuleRestate>,
    /// What the plan has to say about an edited module: why it is still
    /// rebuilt, or what a replace leaves to be done by hand.
    pub(crate) notes: Vec<(ModuleId, &'static str, String)>,
}

/// The finding id of a module that stays a rebuild.
pub(crate) const REBUILD_KEPT: &str = "plan.module-rebuild-kept";
/// The finding id of the statistics a replace leaves stale.
pub(crate) const REPLACED_ANALYZE: &str = "plan.module-replaced-analyze";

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

    /// Which of the modules `changes` edits may be replaced where they stand,
    /// proved on the entry's scratch and the target's catalog.
    async fn prove_replaceable(
        dialect: &E,
        entry: &mut crate::resolution::Entry<'_>,
        conn: &mut Conn,
        target: &crate::db::Target,
        changes: &ChangeSet,
        recorded: &Recorded<'_>,
    ) -> anyhow::Result<Proven>;

    /// Asks again what [`Feature::prove_replaceable`] asked of the target,
    /// inside the transaction of the statement that replaces `id`: before it
    /// runs, and after.
    async fn check_replaced(
        dialect: &E,
        conn: &mut Conn,
        changes: &ChangeSet,
        id: &ModuleId,
        after: bool,
    ) -> anyhow::Result<()>;
}

/// Dispatches [`Feature::prove_replaceable`] from a concrete `dialect` value.
pub(crate) async fn prove_replaceable<E: Features>(
    dialect: &E,
    entry: &mut crate::resolution::Entry<'_>,
    conn: &mut Conn,
    target: &crate::db::Target,
    changes: &ChangeSet,
    recorded: &Recorded<'_>,
) -> anyhow::Result<Proven> {
    E::ModuleReplacement::prove_replaceable(dialect, entry, conn, target, changes, recorded).await
}

/// Dispatches [`Feature::check_replaced`] from a concrete `dialect` value.
pub(crate) async fn check_replaced<E: Features>(
    dialect: &E,
    conn: &mut Conn,
    changes: &ChangeSet,
    id: &ModuleId,
    after: bool,
) -> anyhow::Result<()> {
    E::ModuleReplacement::check_replaced(dialect, conn, changes, id, after).await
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

    async fn prove_replaceable(
        _dialect: &E,
        _entry: &mut crate::resolution::Entry<'_>,
        _conn: &mut Conn,
        _target: &crate::db::Target,
        _changes: &ChangeSet,
        _recorded: &Recorded<'_>,
    ) -> anyhow::Result<Proven> {
        Ok(Proven::default())
    }

    async fn check_replaced(
        _dialect: &E,
        _conn: &mut Conn,
        _changes: &ChangeSet,
        id: &ModuleId,
        _after: bool,
    ) -> anyhow::Result<()> {
        anyhow::bail!(
            "{} has no step that checks a module replaced in place: `{}`",
            E::NAME,
            id.shown()
        )
    }
}

/// PostgreSQL's catalog check for replaced modules.
pub(crate) struct Postgres;

/// The modules `changes` replaces in place, which keep their catalog state.
#[allow(clippy::wildcard_enum_match_arm)]
fn replaced(changes: &ChangeSet) -> impl Iterator<Item = (&ModuleId, &Module, &ModuleRestate)> {
    changes.changes.iter().filter_map(|p| match &p.change {
        Change::Module(ModuleChange::AlterModule {
            id,
            module,
            edit: pbps_model::ModuleEdit::Replace,
            restate,
        }) if matches!(
            module.kind,
            pbps_model::ModuleKind::Function | pbps_model::ModuleKind::Procedure
        ) =>
        {
            Some((id, &**module, restate))
        }
        _ => None,
    })
}

/// [`rebuilt_modules`] without what is replaced in place (#3438).
fn taken_down(
    changes: &ChangeSet,
) -> BTreeMap<ModuleId, (pbps_model::ModuleKind, pbps_model::ModuleKind)> {
    let mut rebuilt = rebuilt_modules(changes);
    for (id, ..) in replaced(changes) {
        rebuilt.remove(id);
    }
    rebuilt
}

/// The edited modules a replace could serve: the plan restates each because its
/// declaration differs, not only to bind it again, and the engine can prove its
/// kind.
#[allow(clippy::wildcard_enum_match_arm)]
fn candidates<'a>(
    dialect: &pbps_pg::Postgres,
    changes: &'a ChangeSet,
    recorded: &Schema,
) -> Vec<(&'a ModuleId, &'a Module)> {
    use pbps_dialect::Dialect;
    changes
        .changes
        .iter()
        .filter_map(|p| match &p.change {
            Change::Module(ModuleChange::AlterModule { id, module, .. })
                if dialect.replaces_proven_modules(module.kind)
                    && recorded.modules.get(id).is_some_and(|old| {
                        old.options != module.options
                            || dialect.normalize_definition(&old.definition)
                                != dialect.normalize_definition(&module.definition)
                    }) =>
            {
                Some((id, &**module))
            }
            _ => None,
        })
        .collect()
}

/// What the target says about each candidate, read in one transaction.
async fn target_facts(
    dialect: &pbps_pg::Postgres,
    conn: &mut Conn,
    candidates: &[(&ModuleId, &Module)],
) -> anyhow::Result<Vec<pbps_pg::modules::replace::TargetFacts>> {
    use pbps_dialect::Dialect;
    let zone = conn
        .session_zone()
        .cloned()
        .unwrap_or_else(pbps_model::SessionZone::utc);
    let framing = dialect.read_transaction_framing(&zone);
    conn.begin(&framing).await?;
    let read = async {
        let mut read = Vec::new();
        for (id, module) in candidates {
            read.push(pbps_pg::modules::replace::target_facts(conn, id, module.kind).await?);
        }
        Ok::<_, pbps_db::DbError>(read)
    }
    .await;
    conn.rollback(&framing).await?;
    Ok(read?)
}

impl Feature<pbps_pg::Postgres> for Postgres {
    const PRESENT: bool = true;

    async fn check_module_rebuilds(
        _dialect: &pbps_pg::Postgres,
        conn: &mut Conn,
        changes: &ChangeSet,
        after: bool,
    ) -> anyhow::Result<ConnectedCheck> {
        let rebuilt = taken_down(changes);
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
        if staged && !taken_down(changes).is_empty() {
            anyhow::bail!(
                "PostgreSQL module rebuilds require a transaction to preserve their catalog state \
                 (ADR-0009 §3); remove --staged and plan again"
            );
        }
        Ok(())
    }

    async fn prove_replaceable(
        dialect: &pbps_pg::Postgres,
        entry: &mut crate::resolution::Entry<'_>,
        conn: &mut Conn,
        target: &crate::db::Target,
        changes: &ChangeSet,
        recorded: &Recorded<'_>,
    ) -> anyhow::Result<Proven> {
        let candidates = candidates(dialect, changes, recorded.base.schema);
        let mut proven = Proven::default();
        if candidates.is_empty() {
            return Ok(proven);
        }
        let facts = target_facts(dialect, conn, &candidates).await?;
        let mut open = Vec::new();
        for ((id, module), facts) in candidates.into_iter().zip(facts) {
            match &facts.rebuild {
                Some(why) => proven.notes.push((id.clone(), REBUILD_KEPT, why.clone())),
                None => open.push((id, module, facts)),
            }
        }
        if open.is_empty() {
            return Ok(proven);
        }
        let answered =
            connected::on_recorded_state(entry, conn, target, dialect, recorded, async |scratch| {
                let mut said = Vec::new();
                for (id, module, _) in &open {
                    said.push(
                        pbps_pg::modules::replace::probe(scratch, dialect, id, module).await?,
                    );
                }
                Ok(said)
            })
            .await?;
        let said = match answered {
            Ok(said) => said,
            Err(why) => open
                .iter()
                .map(|_| {
                    pbps_pg::modules::replace::Probed::Rebuild(format!(
                        "no scratch could be made to hold the recorded state: {why}"
                    ))
                })
                .collect(),
        };
        for ((id, _, facts), said) in open.into_iter().zip(said) {
            match said {
                pbps_pg::modules::replace::Probed::Rebuild(why) => {
                    proven.notes.push((id.clone(), REBUILD_KEPT, why));
                }
                pbps_pg::modules::replace::Probed::Replaced => {
                    for (statistics, table) in &facts.statistics {
                        proven.notes.push((
                            id.clone(),
                            REPLACED_ANALYZE,
                            format!(
                                "{} was computed with the old body; after applying, run \
                                 `ANALYZE` on {}",
                                pbps_model::escape::Escaped(statistics),
                                pbps_model::escape::Escaped(table)
                            ),
                        ));
                    }
                    proven.replaceable.insert(id.clone(), facts.restate);
                }
            }
        }
        Ok(proven)
    }

    async fn check_replaced(
        _dialect: &pbps_pg::Postgres,
        conn: &mut Conn,
        changes: &ChangeSet,
        id: &ModuleId,
        after: bool,
    ) -> anyhow::Result<()> {
        let (_, module, restate) = replaced(changes)
            .find(|(replaced, ..)| *replaced == id)
            .ok_or_else(|| anyhow::anyhow!("no change of this plan replaces `{}`", id.shown()))?;
        pbps_pg::modules::replace::recheck(conn, id, module.kind, restate, after)
            .await
            .map_err(|refused| replace_refused(id, refused))
    }
}

/// What `apply` reports when the target no longer allows a replace.
///
/// `.context()`, not the error interpolated into the text: a catalog read that
/// fails here is a driver error, and kept as the source it stays a frame that
/// `crate::engine::ledger_safe_reason` can redact before the failed
/// deployment is recorded or handed to a hook (DECISIONS 455). The operator
/// still reads the whole sentence through `{:#}`.
fn replace_refused(id: &ModuleId, refused: pbps_db::DbError) -> anyhow::Error {
    anyhow::Error::new(refused).context(format!(
        "replacing `{}` in place; recompute the plan with `pbps plan --db ... --out ...`",
        id.shown()
    ))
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

    /// Every SQL Server module edit is already in place.
    async fn prove_replaceable(
        _dialect: &pbps_mssql::Mssql,
        _entry: &mut crate::resolution::Entry<'_>,
        _conn: &mut Conn,
        _target: &crate::db::Target,
        _changes: &ChangeSet,
        _recorded: &Recorded<'_>,
    ) -> anyhow::Result<Proven> {
        Ok(Proven::default())
    }

    async fn check_replaced(
        _dialect: &pbps_mssql::Mssql,
        _conn: &mut Conn,
        _changes: &ChangeSet,
        _id: &ModuleId,
        _after: bool,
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

    async fn prove_replaceable(
        _dialect: &pbps_sqlite::dialect::Sqlite,
        _entry: &mut crate::resolution::Entry<'_>,
        _conn: &mut Conn,
        _target: &crate::db::Target,
        _changes: &ChangeSet,
        _recorded: &Recorded<'_>,
    ) -> anyhow::Result<Proven> {
        Ok(Proven::default())
    }

    async fn check_replaced(
        _dialect: &pbps_sqlite::dialect::Sqlite,
        _conn: &mut Conn,
        _changes: &ChangeSet,
        _id: &ModuleId,
        _after: bool,
    ) -> anyhow::Result<()> {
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

    #[test]
    fn a_failed_second_ask_keeps_the_driver_error_redactable() {
        let id = ModuleId::Routine("app.f(integer)".parse().unwrap());
        let refused = replace_refused(
            &id,
            pbps_db::DbError::Driver {
                diagnostic: None,
                message: "permission denied for table secret-abc".to_owned(),
                code: Some("42501".to_owned()),
            },
        );
        let recorded = crate::engine::ledger_safe_reason(&refused);
        assert!(!recorded.contains("secret-abc"), "{recorded}");
        assert!(
            recorded.contains("42501") && recorded.contains("app.f"),
            "{recorded}"
        );
        // Negative: a refusal of this tool's own words reaches the record whole.
        let own = replace_refused(
            &id,
            pbps_db::DbError::Refused("a stored dependent holds the old body".to_owned()),
        );
        assert!(
            crate::engine::ledger_safe_reason(&own)
                .contains("a stored dependent holds the old body"),
            "{own:#}"
        );
    }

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
