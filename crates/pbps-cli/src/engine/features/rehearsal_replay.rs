//! Holding a deployment to the rehearsal its plan records (DEC-2798.30).
//!
//! Where a plan leaves one of a table's own indexes to a partition attach, or to
//! an index or exclusion the parent gains, connected planning rehearses the
//! statement and records on the change what it read of the relations and what
//! the engine did (DEC-1671.2, DEC-1671.3). Apply replays that record at three
//! positions: every record before the plan's first statement, one record just
//! ahead of its statement, and what the engine did just after it (DEC-3083.1).
//! This module is those three answers. The positions that call them, the
//! planning that writes a record and the routing of the connected rehearsal
//! stay where they are.
//!
//! [`Postgres`] compares, locks and confirms. [`Absent`] cannot check a record:
//! it passes a plan that holds none, and refuses a plan that holds one and a
//! statement that runs under one. SQL Server and SQLite select [`Absent`].

use pbps_cli::resolver::server::PlanningDialect;
use pbps_db::Conn;
use pbps_model::{Change, ChangeSet};

use super::Features;

/// Whether engine `E` checks recorded rehearsals. An engine that only refuses a
/// plan that carries one does not.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) const fn is_present<E: Features>() -> bool {
    <E::RehearsalReplay as Feature<E>>::PRESENT
}

/// Replaying the rehearsal a plan records, around its statements.
#[allow(async_fn_in_trait)]
pub(crate) trait Feature<E: crate::emission::Engine + PlanningDialect> {
    const PRESENT: bool;

    /// Holds the target to every rehearsal the plan records, before its first
    /// statement (DEC-1671.2, DEC-1671.3).
    ///
    /// An engine that records none refuses a plan that holds one rather than
    /// skip it.
    async fn check_rehearsed(
        dialect: &E,
        conn: &mut Conn,
        changes: &ChangeSet,
    ) -> anyhow::Result<()>;

    /// The same just before one recorded statement runs, in its transaction, as
    /// `pinned` records it less what the plan has done by then.
    async fn hold_rehearsed(
        dialect: &E,
        conn: &mut Conn,
        changes: &ChangeSet,
        pinned: &Change,
    ) -> anyhow::Result<()>;

    /// And just after that statement, in the same transaction: what the engine
    /// did is what `pinned` records, or the statement is refused and rolled back
    /// (DEC-3083.1).
    async fn confirm_rehearsed(
        dialect: &E,
        conn: &mut Conn,
        changes: &ChangeSet,
        pinned: &Change,
    ) -> anyhow::Result<()>;
}

/// Dispatches [`Feature::check_rehearsed`] from a concrete `dialect` value.
pub(crate) async fn check_rehearsed<E: Features>(
    dialect: &E,
    conn: &mut Conn,
    changes: &ChangeSet,
) -> anyhow::Result<()> {
    E::RehearsalReplay::check_rehearsed(dialect, conn, changes).await
}

/// Dispatches [`Feature::hold_rehearsed`] from a concrete `dialect` value.
pub(crate) async fn hold_rehearsed<E: Features>(
    dialect: &E,
    conn: &mut Conn,
    changes: &ChangeSet,
    pinned: &Change,
) -> anyhow::Result<()> {
    E::RehearsalReplay::hold_rehearsed(dialect, conn, changes, pinned).await
}

/// Dispatches [`Feature::confirm_rehearsed`] from a concrete `dialect` value.
pub(crate) async fn confirm_rehearsed<E: Features>(
    dialect: &E,
    conn: &mut Conn,
    changes: &ChangeSet,
    pinned: &Change,
) -> anyhow::Result<()> {
    E::RehearsalReplay::confirm_rehearsed(dialect, conn, changes, pinned).await
}

/// PostgreSQL compares the record with its catalog, locking around the recorded
/// statement.
pub(crate) struct Postgres;

impl Feature<pbps_pg::Postgres> for Postgres {
    const PRESENT: bool = true;

    /// Compares every recorded relation with the whole record.
    async fn check_rehearsed(
        _dialect: &pbps_pg::Postgres,
        conn: &mut Conn,
        changes: &ChangeSet,
    ) -> anyhow::Result<()> {
        Ok(pbps_pg::adoption::check(conn, changes).await?)
    }

    /// Locks the recorded relations and compares them as they should stand now.
    async fn hold_rehearsed(
        _dialect: &pbps_pg::Postgres,
        conn: &mut Conn,
        changes: &ChangeSet,
        pinned: &Change,
    ) -> anyhow::Result<()> {
        Ok(pbps_pg::adoption::hold(conn, changes, pinned).await?)
    }

    /// Reads what the statement did and refuses what the record does not say.
    async fn confirm_rehearsed(
        _dialect: &pbps_pg::Postgres,
        conn: &mut Conn,
        changes: &ChangeSet,
        pinned: &Change,
    ) -> anyhow::Result<()> {
        Ok(pbps_pg::adoption::confirm(conn, changes, pinned).await?)
    }
}

/// The shared answer of an engine that cannot check a recorded rehearsal.
pub(crate) struct Absent;

impl<E: crate::emission::Engine + PlanningDialect> Feature<E> for Absent {
    const PRESENT: bool = false;

    /// Passes a plan that records no rehearsal and refuses one that does.
    async fn check_rehearsed(
        _dialect: &E,
        _conn: &mut Conn,
        changes: &ChangeSet,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(
            !changes.changes.iter().any(|p| matches!(
                &p.change,
                pbps_model::Change::Partition(pbps_model::PartitionChange::AttachPartition {
                    rehearsal: Some(_),
                    ..
                })
            ) || pbps_model::adoption::record(&p.change).is_some()),
            "this plan records a rehearsal, which this engine cannot check; plan again against \
             the database"
        );
        Ok(())
    }

    /// Refuses every statement that runs under a rehearsal.
    async fn hold_rehearsed(
        _dialect: &E,
        _conn: &mut Conn,
        _changes: &ChangeSet,
        _pinned: &Change,
    ) -> anyhow::Result<()> {
        anyhow::bail!(
            "this statement runs under a rehearsal, which this engine cannot check; plan again \
             against the database"
        )
    }

    /// Refuses to confirm what it could not have held.
    async fn confirm_rehearsed(
        _dialect: &E,
        _conn: &mut Conn,
        _changes: &ChangeSet,
        _pinned: &Change,
    ) -> anyhow::Result<()> {
        anyhow::bail!(
            "this statement runs under a rehearsal, which this engine cannot check; plan again \
             against the database"
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::plan_session::sqlite::test_support::{TempDb, now};
    use pbps_config::DialectName;
    use pbps_model::adoption::{AdditionRehearsal, AttachRehearsal};
    use pbps_model::{
        Index, IndexChange, IndexMethod, PartitionBound, PartitionChange, PlannedChange, Table,
        TableName,
    };

    const PLAN_REFUSAL: &str = "this plan records a rehearsal, which this engine cannot check; \
                                plan again against the database";
    const STATEMENT_REFUSAL: &str = "this statement runs under a rehearsal, which this engine \
                                     cannot check; plan again against the database";

    const fn present_of<E: Features>(_: &E) -> bool {
        is_present::<E>()
    }

    fn attach(rehearsal: Option<AttachRehearsal>) -> Change {
        Change::Partition(PartitionChange::AttachPartition {
            uid: "t_a1b2c3".parse().expect("table identity"),
            table: TableName::new("app", "child"),
            parent: TableName::new("app", "parent"),
            bound: PartitionBound::Default,
            key: Vec::new(),
            shape: Box::new(Table::default()),
            rehearsal: rehearsal.map(Box::new),
        })
    }

    fn add_index(rehearsal: Option<AdditionRehearsal>) -> Change {
        Change::Index(IndexChange::AddIndex {
            table: TableName::new("app", "parent"),
            name: "ix".into(),
            index: Box::new(Index {
                columns: Vec::new(),
                include: Vec::new(),
                unique: false,
                filter: None,
                method: IndexMethod::Btree,
                storage_parameters: Default::default(),
                filegroup: None,
            }),
            clustered: false,
            rehearsal: rehearsal.map(Box::new),
        })
    }

    /// One change of each kind that can carry a record, each carrying one.
    fn recorded() -> [Change; 2] {
        [
            attach(Some(AttachRehearsal {
                parent: Vec::new(),
                table: Vec::new(),
                kept: Default::default(),
            })),
            add_index(Some(AdditionRehearsal {
                partitions: Vec::new(),
            })),
        ]
    }

    fn plan(changes: impl IntoIterator<Item = Change>) -> ChangeSet {
        ChangeSet {
            changes: changes.into_iter().map(PlannedChange::new).collect(),
        }
    }

    /// Plans that record nothing: empty, and the same kinds of change without a
    /// record.
    fn unrecorded() -> [ChangeSet; 2] {
        [ChangeSet::default(), plan([attach(None), add_index(None)])]
    }

    fn refuses_what_it_cannot_check<E: Features>(dialect: &E) {
        let (_tmp, mut conn) = TempDb::create();
        for changes in unrecorded() {
            now(check_rehearsed(dialect, &mut conn, &changes))
                .expect("a plan that records no rehearsal has none to check");
        }
        for pinned in recorded() {
            // Behind an unrecorded change, so that no record is missed for not
            // being first.
            let changes = plan([add_index(None), pinned.clone()]);
            let refusal = now(check_rehearsed(dialect, &mut conn, &changes))
                .expect_err("a record cannot be skipped");
            assert_eq!(refusal.to_string(), PLAN_REFUSAL);
            let refusal = now(hold_rehearsed(dialect, &mut conn, &changes, &pinned))
                .expect_err("a recorded statement cannot be held");
            assert_eq!(refusal.to_string(), STATEMENT_REFUSAL);
            let refusal = now(confirm_rehearsed(dialect, &mut conn, &changes, &pinned))
                .expect_err("a recorded statement cannot be confirmed");
            assert_eq!(refusal.to_string(), STATEMENT_REFUSAL);
        }
    }

    #[test]
    fn only_postgres_checks_recorded_rehearsals() {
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
    fn postgres_reads_nothing_for_a_plan_that_records_no_rehearsal() {
        let (_tmp, mut conn) = TempDb::create();
        for changes in unrecorded() {
            now(check_rehearsed(
                &pbps_pg::Postgres::new(),
                &mut conn,
                &changes,
            ))
            .expect("nothing recorded is nothing to read");
        }
    }

    #[test]
    fn postgres_does_not_pass_a_record_it_cannot_read() {
        let (_tmp, mut conn) = TempDb::create();
        let [attached, _] = recorded();
        // The connection holds no PostgreSQL catalog: the comparison fails
        // instead of finding nothing to object to.
        let refusal = now(check_rehearsed(
            &pbps_pg::Postgres::new(),
            &mut conn,
            &plan([attached]),
        ))
        .expect_err("an unreadable catalog is not a matching one")
        .to_string();
        assert_ne!(refusal, PLAN_REFUSAL);
    }

    #[test]
    fn postgres_refuses_a_statement_the_plan_does_not_record() {
        let (_tmp, mut conn) = TempDb::create();
        let postgres = pbps_pg::Postgres::new();
        let changes = ChangeSet::default();
        let [pinned, _] = recorded();
        let held = now(hold_rehearsed(&postgres, &mut conn, &changes, &pinned))
            .expect_err("a statement outside the plan cannot be held");
        let confirmed = now(confirm_rehearsed(&postgres, &mut conn, &changes, &pinned))
            .expect_err("a statement outside the plan cannot be confirmed");
        for refusal in [held, confirmed] {
            assert!(
                refusal
                    .to_string()
                    .contains("is not one of the plan's recorded rehearsals"),
                "{refusal}"
            );
        }
    }

    #[test]
    fn sql_server_refuses_a_rehearsal_it_cannot_check() {
        refuses_what_it_cannot_check(&pbps_mssql::Mssql);
    }

    #[test]
    fn sqlite_refuses_a_rehearsal_it_cannot_check() {
        refuses_what_it_cannot_check(&pbps_sqlite::dialect::Sqlite::default());
    }
}
