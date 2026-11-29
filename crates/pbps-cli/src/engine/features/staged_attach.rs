//! Attaching a table as a partition (DEC-2798.31).
//!
//! A staged attach on PostgreSQL first writes a temporary `CHECK` that implies
//! the partition bound and validates it in a step of its own, so that the
//! attach skips its scan under the strong lock (DEC-1638.1). This module holds
//! what is engine-specific about that and about planning an attach: the
//! constraint names the planning dialect must see before it chooses the `CHECK`
//! (DEC-2126.1), the resolver rehearsal that says which indexes each attach
//! takes (DEC-1671.2), the recovery of a validation that failed, and the checks
//! a run left standing, which `baseline` finds and drops. The staged steps,
//! checkpoints and transactions that call these stay where they are.
//!
//! [`Postgres`] answers all of it. [`Mssql`] and [`Sqlite`] write no such
//! `CHECK`: they plan with the dialect unchanged, record no rehearsal, recover
//! nothing and find nothing standing. SQLite's read of standing checks still
//! refuses a connection that is not to a SQLite file, and each refuses a request
//! to drop a check in its own words, so the module has no `Absent`.

use pbps_cli::resolver::server::PlanningDialect;
use pbps_db::Conn;
use pbps_dialect::{ScanCheck, Statement};
use pbps_model::{Hints, IdsFile, Schema};

use super::Features;
use crate::engine::apply_session::sqlite::refuse_if;
use crate::engine::plan_session::sqlite::sqlite_conn;

/// Whether engine `E` stages a partition attach under a temporary `CHECK`. An
/// engine that only answers that it writes none does not.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) const fn is_present<E: Features>() -> bool {
    <E::StagedAttach as Feature<E>>::PRESENT
}

/// Planning an attach, and managing the temporary `CHECK` of a staged one.
#[allow(async_fn_in_trait)]
pub(crate) trait Feature<E: crate::emission::Engine + PlanningDialect> {
    const PRESENT: bool;

    /// The dialect a staged plan is made with: the attaching identities
    /// observed under their current names, before the differ chooses their
    /// optional scan CHECK (DEC-2126.1). Returns `E`, which is why the
    /// planning positions are statically dispatched.
    ///
    /// Neutral (the dialect unchanged) for an engine that has no attach names.
    async fn staged_attach_dialect(
        dialect: &E,
        conn: &mut Conn,
        before: pbps_diff::Side<'_>,
        after: pbps_diff::Side<'_>,
    ) -> anyhow::Result<E>;

    /// Asks the resolver's scratch which of a table's indexes each attach
    /// takes, from the two relations as the planning read found them, and
    /// records the answers in `hints` (DEC-1671.2).
    ///
    /// Neutral for an engine that rehearses no attach: unanswered, each index
    /// an attach might take is dropped ahead of it.
    #[allow(clippy::too_many_arguments)]
    async fn attach_rehearsal_hints(
        dialect: &E,
        scratch: Option<&mut crate::resolution::Entry<'_>>,
        conn: &mut Conn,
        target: &crate::db::Target,
        before: pbps_diff::Side<'_>,
        after: pbps_diff::Side<'_>,
        read_back: &Schema,
        relations: &pbps_model::adoption::Relations,
        hints: &mut Hints,
    ) -> anyhow::Result<()>;

    /// Recover validation after a staged step's caller has rolled its transaction back.
    ///
    /// `None` is the engine's statement that the statement left no validation
    /// to recover. Required: an answer from an engine that was never asked
    /// would leave a failed validation unexplained.
    async fn recover_failed_validation(
        dialect: &E,
        conn: &mut Conn,
        statement: &Statement,
    ) -> Option<String>;

    /// The temporary CHECKs a staged attach left on its tables, which
    /// `baseline` takes out before it takes the database as it stands (#1638,
    /// DEC-1638.1).
    ///
    /// Only under the exact name a table's identity in the project's ids file
    /// gives: never by a prefix. Not from the ledger: `baseline` is the remedy
    /// for an entry this build cannot read (DECISIONS 203), and a run that dies
    /// between the `ADD` and the `VALIDATE`'s checkpoint records nothing, so no
    /// entry's kind or ids can be asked first. No declared constraint can hold
    /// the name, the database cannot be read while a `NOT VALID` one stands, and
    /// a validated one is pbps's own.
    ///
    /// Required: whether an engine's staged plans write such a CHECK is a fact
    /// about the engine, and an empty answer from an engine that was never
    /// asked would let `baseline` read a database with one standing.
    async fn standing_scan_checks(
        dialect: &E,
        conn: &mut Conn,
        ids: &IdsFile,
    ) -> anyhow::Result<Vec<ScanCheck>>;

    /// Drops `checks`, inside the transaction `baseline` records in (#2127).
    /// Neutral code decides there is something to drop and names each for the
    /// record.
    async fn drop_scan_checks(
        dialect: &E,
        conn: &mut Conn,
        checks: &[ScanCheck],
    ) -> anyhow::Result<()>;
}

/// Dispatches [`Feature::staged_attach_dialect`] from a concrete `dialect`
/// value.
pub(crate) async fn staged_attach_dialect<E: Features>(
    dialect: &E,
    conn: &mut Conn,
    before: pbps_diff::Side<'_>,
    after: pbps_diff::Side<'_>,
) -> anyhow::Result<E> {
    E::StagedAttach::staged_attach_dialect(dialect, conn, before, after).await
}

/// Dispatches [`Feature::attach_rehearsal_hints`] from a concrete `dialect`
/// value.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn attach_rehearsal_hints<E: Features>(
    dialect: &E,
    scratch: Option<&mut crate::resolution::Entry<'_>>,
    conn: &mut Conn,
    target: &crate::db::Target,
    before: pbps_diff::Side<'_>,
    after: pbps_diff::Side<'_>,
    read_back: &Schema,
    relations: &pbps_model::adoption::Relations,
    hints: &mut Hints,
) -> anyhow::Result<()> {
    E::StagedAttach::attach_rehearsal_hints(
        dialect, scratch, conn, target, before, after, read_back, relations, hints,
    )
    .await
}

/// Dispatches [`Feature::recover_failed_validation`] from a concrete `dialect`
/// value.
pub(crate) async fn recover_failed_validation<E: Features>(
    dialect: &E,
    conn: &mut Conn,
    statement: &Statement,
) -> Option<String> {
    E::StagedAttach::recover_failed_validation(dialect, conn, statement).await
}

/// Dispatches [`Feature::standing_scan_checks`] from a concrete `dialect`
/// value.
pub(crate) async fn standing_scan_checks<E: Features>(
    dialect: &E,
    conn: &mut Conn,
    ids: &IdsFile,
) -> anyhow::Result<Vec<ScanCheck>> {
    E::StagedAttach::standing_scan_checks(dialect, conn, ids).await
}

/// Dispatches [`Feature::drop_scan_checks`] from a concrete `dialect` value.
pub(crate) async fn drop_scan_checks<E: Features>(
    dialect: &E,
    conn: &mut Conn,
    checks: &[ScanCheck],
) -> anyhow::Result<()> {
    E::StagedAttach::drop_scan_checks(dialect, conn, checks).await
}

/// PostgreSQL reads attach names, rehearses attaches and manages the temporary
/// `CHECK`.
pub(crate) struct Postgres;

impl Feature<pbps_pg::Postgres> for Postgres {
    const PRESENT: bool = true;

    /// A staged plan's table-local name facts, read beside its schema facts.
    /// Identities map a renamed attaching table back to its current catalog
    /// name. Preserve the project's dialect and ordinary planning's unknown
    /// server version.
    async fn staged_attach_dialect(
        dialect: &pbps_pg::Postgres,
        conn: &mut Conn,
        before: pbps_diff::Side<'_>,
        after: pbps_diff::Side<'_>,
    ) -> anyhow::Result<pbps_pg::Postgres> {
        let attaching = after
            .ids
            .tables
            .iter()
            .filter_map(|(uid, name)| {
                let table = after.schema.tables.get(name)?;
                table.partition_of.as_ref()?;
                let live = before.ids.tables.get(uid)?;
                let standing = before.schema.tables.get(live)?;
                standing
                    .partition_of
                    .is_none()
                    .then(|| (uid.clone(), live.clone()))
            })
            .collect();
        Ok(crate::emission::Engine::with_attach_constraint_names(
            dialect,
            pbps_pg::staged::attach_constraint_names(conn, &attaching).await?,
        ))
    }

    /// Rehearses, on the resolver's scratch, the attaches the plan has a
    /// question about; without a scratch entry there is nobody to ask.
    async fn attach_rehearsal_hints(
        dialect: &pbps_pg::Postgres,
        scratch: Option<&mut crate::resolution::Entry<'_>>,
        conn: &mut Conn,
        target: &crate::db::Target,
        before: pbps_diff::Side<'_>,
        after: pbps_diff::Side<'_>,
        read_back: &Schema,
        relations: &pbps_model::adoption::Relations,
        hints: &mut pbps_model::Hints,
    ) -> anyhow::Result<()> {
        if let Some(entry) = scratch {
            let questions = pbps_diff::attach::questions(before, after, dialect, hints, read_back);
            if !questions.is_empty() {
                // The scratch run's future stays out of the planner's, as the
                // retained comparison's does.
                hints.attach_rehearsals = Box::pin(crate::resolution::attach::rehearse(
                    entry, conn, target, before, hints, dialect, &questions, relations,
                ))
                .await?;
            }
        }
        Ok(())
    }

    /// A staged attach's temporary CHECK is validated in a step of its own; when
    /// that step fails, what the rolled-back transaction held is read again to
    /// say why.
    async fn recover_failed_validation(
        _dialect: &pbps_pg::Postgres,
        conn: &mut Conn,
        statement: &pbps_dialect::Statement,
    ) -> Option<String> {
        let check = statement
            .scan_check
            .as_ref()
            .filter(|check| check.step == pbps_dialect::ScanCheckStep::Validate)?;
        Some(pbps_pg::staged::recover_failed_validation(conn, check).await)
    }

    /// Looks for each identified table's check by its exact name.
    async fn standing_scan_checks(
        _dialect: &pbps_pg::Postgres,
        conn: &mut Conn,
        ids: &IdsFile,
    ) -> anyhow::Result<Vec<pbps_dialect::ScanCheck>> {
        Ok(pbps_pg::staged::standing_scan_checks(conn, &ids.tables).await?)
    }

    /// Drops the checks [`Feature::standing_scan_checks`] found.
    async fn drop_scan_checks(
        _dialect: &pbps_pg::Postgres,
        conn: &mut Conn,
        checks: &[pbps_dialect::ScanCheck],
    ) -> anyhow::Result<()> {
        Ok(pbps_pg::staged::drop_scan_checks(conn, checks).await?)
    }
}

/// SQL Server writes no temporary `CHECK` for an attach.
pub(crate) struct Mssql;

impl Feature<pbps_mssql::Mssql> for Mssql {
    const PRESENT: bool = false;

    /// Plans with the dialect unchanged: there are no attach names to read.
    async fn staged_attach_dialect(
        dialect: &pbps_mssql::Mssql,
        _conn: &mut Conn,
        _before: pbps_diff::Side<'_>,
        _after: pbps_diff::Side<'_>,
    ) -> anyhow::Result<pbps_mssql::Mssql> {
        Ok(*dialect)
    }

    /// Records no hint: no attach is rehearsed.
    async fn attach_rehearsal_hints(
        _dialect: &pbps_mssql::Mssql,
        _scratch: Option<&mut crate::resolution::Entry<'_>>,
        _conn: &mut Conn,
        _target: &crate::db::Target,
        _before: pbps_diff::Side<'_>,
        _after: pbps_diff::Side<'_>,
        _read_back: &Schema,
        _relations: &pbps_model::adoption::Relations,
        _hints: &mut pbps_model::Hints,
    ) -> anyhow::Result<()> {
        Ok(())
    }

    /// SQL Server does not emit a staged attach's temporary CHECK.
    async fn recover_failed_validation(
        _dialect: &pbps_mssql::Mssql,
        _conn: &mut Conn,
        _statement: &pbps_dialect::Statement,
    ) -> Option<String> {
        None
    }

    /// SQL Server's staged plans write no temporary CHECK.
    async fn standing_scan_checks(
        _dialect: &pbps_mssql::Mssql,
        _conn: &mut Conn,
        _ids: &IdsFile,
    ) -> anyhow::Result<Vec<pbps_dialect::ScanCheck>> {
        Ok(Vec::new())
    }

    /// Refuses by name a non-empty request to drop.
    async fn drop_scan_checks(
        _dialect: &pbps_mssql::Mssql,
        _conn: &mut Conn,
        checks: &[pbps_dialect::ScanCheck],
    ) -> anyhow::Result<()> {
        anyhow::ensure!(
            checks.is_empty(),
            "SQL Server writes no temporary CHECK for a staged attach, so there is none to drop"
        );
        Ok(())
    }
}

/// SQLite has no partitions and writes no temporary `CHECK`.
pub(crate) struct Sqlite;

impl Feature<pbps_sqlite::dialect::Sqlite> for Sqlite {
    const PRESENT: bool = false;

    /// Plans with the dialect unchanged: there are no attach names to read.
    async fn staged_attach_dialect(
        dialect: &pbps_sqlite::dialect::Sqlite,
        _conn: &mut Conn,
        _before: pbps_diff::Side<'_>,
        _after: pbps_diff::Side<'_>,
    ) -> anyhow::Result<pbps_sqlite::dialect::Sqlite> {
        Ok(*dialect)
    }

    /// Records no hint: no attach is rehearsed.
    async fn attach_rehearsal_hints(
        _dialect: &pbps_sqlite::dialect::Sqlite,
        _scratch: Option<&mut crate::resolution::Entry<'_>>,
        _conn: &mut Conn,
        _target: &crate::db::Target,
        _before: pbps_diff::Side<'_>,
        _after: pbps_diff::Side<'_>,
        _read_back: &Schema,
        _relations: &pbps_model::adoption::Relations,
        _hints: &mut pbps_model::Hints,
    ) -> anyhow::Result<()> {
        Ok(())
    }

    /// Does not exist on this engine: SQLite has no partitions and never emits
    /// a staged attach's temporary `CHECK` validation step.
    async fn recover_failed_validation(
        _dialect: &pbps_sqlite::dialect::Sqlite,
        _conn: &mut Conn,
        _statement: &pbps_dialect::Statement,
    ) -> Option<String> {
        None
    }

    /// Does not exist on this engine: SQLite has no partitions and writes no
    /// staged-attach temporary `CHECK`.
    async fn standing_scan_checks(
        _dialect: &pbps_sqlite::dialect::Sqlite,
        conn: &mut Conn,
        _ids: &IdsFile,
    ) -> anyhow::Result<Vec<pbps_dialect::ScanCheck>> {
        let _ = sqlite_conn(conn)?;
        Ok(Vec::new())
    }

    /// Does not exist on this engine: SQLite writes no staged-attach temporary
    /// `CHECK`, so a non-empty list is refused by name.
    async fn drop_scan_checks(
        _dialect: &pbps_sqlite::dialect::Sqlite,
        _conn: &mut Conn,
        checks: &[pbps_dialect::ScanCheck],
    ) -> anyhow::Result<()> {
        refuse_if(
            !checks.is_empty(),
            "SQLite writes no temporary CHECK for a staged attach, so there is none to drop",
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::plan_session::sqlite::test_support::{TempDb, now};
    use pbps_config::DialectName;
    use pbps_db::Driver;
    use pbps_dialect::ScanCheckStep;
    use pbps_model::{PartitionBound, PartitionOf, Table, TableName, adoption::Relations};

    const fn present_of<E: Features>(_: &E) -> bool {
        is_present::<E>()
    }

    fn scan_check() -> ScanCheck {
        ScanCheck {
            table: TableName::new("app", "child"),
            name: "pbps_scan".into(),
            step: ScanCheckStep::Validate,
        }
    }

    /// A statement of a staged attach at `step`, or an ordinary one.
    fn statement(step: Option<ScanCheckStep>) -> Statement {
        let mut statement = Statement::new("SELECT 1");
        statement.scan_check = step.map(|step| ScanCheck {
            step,
            ..scan_check()
        });
        statement
    }

    /// A table that stands alone before the plan and is a partition after it.
    fn attaching() -> (Schema, Schema, IdsFile) {
        let name = TableName::new("app", "child");
        let mut before = Schema::default();
        before.tables.insert(name.clone(), Table::default());
        let mut after = Schema::default();
        after.tables.insert(
            name.clone(),
            Table {
                partition_of: Some(PartitionOf {
                    parent: TableName::new("app", "parent"),
                    bound: PartitionBound::Default,
                    columns: Default::default(),
                }),
                ..Table::default()
            },
        );
        let mut ids = IdsFile::default();
        ids.tables
            .insert("t_a1b2c3".parse().expect("table identity"), name);
        (before, after, ids)
    }

    /// The dialect the engine plans a staged attach of that table with.
    fn attach_dialect<E: Features>(dialect: &E, conn: &mut Conn) -> anyhow::Result<E> {
        let (before, after, ids) = attaching();
        now(staged_attach_dialect(
            dialect,
            conn,
            pbps_diff::Side {
                schema: &before,
                ids: &ids,
            },
            pbps_diff::Side {
                schema: &after,
                ids: &ids,
            },
        ))
    }

    /// Asks for the attach hints with no resolver scratch and returns whether
    /// any rehearsal was recorded.
    fn rehearsals_without_a_scratch<E: Features>(dialect: &E) -> usize {
        let (_tmp, mut conn) = TempDb::create();
        let target = crate::db::target_from_connection("unused.db", Driver::Sqlite);
        let (before, after, ids) = attaching();
        let mut hints = Hints::default();
        now(attach_rehearsal_hints(
            dialect,
            None,
            &mut conn,
            &target,
            pbps_diff::Side {
                schema: &before,
                ids: &ids,
            },
            pbps_diff::Side {
                schema: &after,
                ids: &ids,
            },
            &before,
            &Relations::default(),
            &mut hints,
        ))
        .expect("hints without a scratch are never refused");
        hints.attach_rehearsals.len()
    }

    /// The refusal of dropping a check, after an empty request passes.
    fn drop_refusal<E: Features>(dialect: &E, conn: &mut Conn) -> String {
        now(drop_scan_checks(dialect, conn, &[])).expect("nothing to drop is not refused");
        now(drop_scan_checks(dialect, conn, &[scan_check()]))
            .expect_err("this engine writes no check to drop")
            .to_string()
    }

    fn recovers_nothing<E: Features>(dialect: &E, conn: &mut Conn) {
        for step in [
            None,
            Some(ScanCheckStep::Add),
            Some(ScanCheckStep::Validate),
        ] {
            assert_eq!(
                now(recover_failed_validation(dialect, conn, &statement(step))),
                None,
                "{step:?}"
            );
        }
    }

    #[test]
    fn only_postgres_stages_an_attach_under_a_temporary_check() {
        assert!(is_present::<pbps_pg::Postgres>());
        assert!(!is_present::<pbps_mssql::Mssql>());
        assert!(!is_present::<pbps_sqlite::dialect::Sqlite>());

        for &dialect in DialectName::ALL {
            let present =
                pbps_cli::with_plan_dialect!(crate::dialect_for(dialect), |d| { present_of(&d) });
            match dialect {
                DialectName::Postgres => assert!(present),
                DialectName::Mssql | DialectName::Sqlite => assert!(!present),
            }
        }
    }

    #[test]
    fn postgres_does_not_plan_an_attach_from_names_it_could_not_read() {
        let (_tmp, mut conn) = TempDb::create();
        // The connection holds no PostgreSQL catalog: an unread name is not a
        // free one.
        assert!(attach_dialect(&pbps_pg::Postgres::new(), &mut conn).is_err());
    }

    #[test]
    fn postgres_recovers_only_a_failed_validation() {
        let (_tmp, mut conn) = TempDb::create();
        let postgres = pbps_pg::Postgres::new();
        for step in [None, Some(ScanCheckStep::Add)] {
            assert_eq!(
                now(recover_failed_validation(
                    &postgres,
                    &mut conn,
                    &statement(step)
                )),
                None,
                "{step:?}"
            );
        }
        // The cleanup cannot read this connection, and says the check may
        // remain rather than that nothing was left.
        let outcome = now(recover_failed_validation(
            &postgres,
            &mut conn,
            &statement(Some(ScanCheckStep::Validate)),
        ))
        .expect("a failed validation is always explained");
        assert!(outcome.contains("it may remain `NOT VALID`"), "{outcome}");
    }

    #[test]
    fn postgres_does_not_report_unreadable_scan_checks_as_none() {
        let (_tmp, mut conn) = TempDb::create();
        let postgres = pbps_pg::Postgres::new();
        assert!(
            now(standing_scan_checks(
                &postgres,
                &mut conn,
                &IdsFile::default()
            ))
            .is_err()
        );
        now(drop_scan_checks(&postgres, &mut conn, &[])).expect("nothing to drop runs nothing");
    }

    #[test]
    fn postgres_records_no_attach_rehearsal_without_a_resolver_scratch() {
        assert_eq!(rehearsals_without_a_scratch(&pbps_pg::Postgres::new()), 0);
    }

    #[test]
    fn sql_server_plans_and_recovers_no_attach_check() {
        let (_tmp, mut conn) = TempDb::create();
        let mssql = pbps_mssql::Mssql;
        assert!(attach_dialect(&mssql, &mut conn).is_ok());
        assert_eq!(rehearsals_without_a_scratch(&mssql), 0);
        recovers_nothing(&mssql, &mut conn);
        assert!(
            now(standing_scan_checks(&mssql, &mut conn, &IdsFile::default()))
                .expect("none stand")
                .is_empty()
        );
    }

    #[test]
    fn sql_server_refuses_to_drop_a_scan_check_in_its_own_words() {
        let (_tmp, mut conn) = TempDb::create();
        assert_eq!(
            drop_refusal(&pbps_mssql::Mssql, &mut conn),
            "SQL Server writes no temporary CHECK for a staged attach, so there is none to drop"
        );
    }

    #[test]
    fn sqlite_plans_and_recovers_no_attach_check() {
        let (_tmp, mut conn) = TempDb::create();
        let sqlite = pbps_sqlite::dialect::Sqlite::default();
        assert!(attach_dialect(&sqlite, &mut conn).is_ok());
        assert_eq!(rehearsals_without_a_scratch(&sqlite), 0);
        recovers_nothing(&sqlite, &mut conn);
        assert!(
            now(standing_scan_checks(
                &sqlite,
                &mut conn,
                &IdsFile::default()
            ))
            .expect("none stand")
            .is_empty()
        );
    }

    #[test]
    fn sqlite_refuses_to_drop_a_scan_check_in_its_own_words() {
        let (_tmp, mut conn) = TempDb::create();
        assert_eq!(
            drop_refusal(&pbps_sqlite::dialect::Sqlite::default(), &mut conn),
            "SQLite writes no temporary CHECK for a staged attach, so there is none to drop"
        );
    }
}
