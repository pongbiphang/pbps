//! The catalog evidence `baseline` asks before it hands a held partition over
//! (DEC-2798.42).
//!
//! A partition a drop intent names can be read as one of its parent's external
//! partitions before it is dropped, and a baseline would then hand it over
//! (#1852). An engine that records which database and which relation a held
//! partition was lets `baseline` tell that case from a replacement of the same
//! name (DEC-1852.1, ADR-0018). The refusal stays with `baseline`, in
//! [`crate::deploy`]'s ledger commands.
//!
//! [`Postgres`] reads its catalog. [`Mssql`] and [`Sqlite`] record no such
//! evidence and answer `None`. SQLite's answer first refuses a connection that
//! is not to a SQLite file, so the two differ and the module has no `Absent`.

use pbps_cli::resolver::server::PlanningDialect;
use pbps_db::{Conn, DbError};
use pbps_model::baseline_evidence::BaselineCatalog;

use super::Features;
use crate::engine::plan_session::sqlite::sqlite_conn;

/// Whether engine `E` records catalog evidence for a baseline. An engine that
/// only answers that it records none does not.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) const fn is_present<E: Features>() -> bool {
    <E::HandoverCatalog as Feature<E>>::PRESENT
}

/// Reading the catalog evidence a partition handover is judged by.
#[allow(async_fn_in_trait)]
pub(crate) trait Feature<E: crate::emission::Engine + PlanningDialect> {
    const PRESENT: bool;

    /// The opaque catalog evidence `baseline` asks before it hands a held
    /// partition over (DEC-1852.1, ADR-0018): whether the engine records one
    /// at all, and what it read. Neutral code keeps the refusal, and keeps the
    /// retained parent-and-bound refusal when the answer is `None`.
    ///
    /// Required, for the reason of
    /// [`standing_scan_checks`](super::staged_attach::standing_scan_checks):
    /// `None` is the engine's statement that it records no such evidence.
    async fn handover_catalog(
        dialect: &E,
        conn: &mut Conn,
    ) -> Result<Option<BaselineCatalog>, DbError>;
}

/// Dispatches [`Feature::handover_catalog`] from a concrete `dialect` value.
pub(crate) async fn handover_catalog<E: Features>(
    dialect: &E,
    conn: &mut Conn,
) -> Result<Option<BaselineCatalog>, DbError> {
    E::HandoverCatalog::handover_catalog(dialect, conn).await
}

/// PostgreSQL's evidence is read from its catalog.
pub(crate) struct Postgres;

impl Feature<pbps_pg::Postgres> for Postgres {
    const PRESENT: bool = true;

    /// Reads the database's identity and its relations in one statement.
    async fn handover_catalog(
        _dialect: &pbps_pg::Postgres,
        conn: &mut Conn,
    ) -> Result<Option<BaselineCatalog>, DbError> {
        pbps_pg::catalog::baseline_catalog(conn).await
    }
}

/// SQL Server records no evidence to read.
pub(crate) struct Mssql;

impl Feature<pbps_mssql::Mssql> for Mssql {
    const PRESENT: bool = false;

    /// SQL Server records no catalog evidence for a baseline.
    async fn handover_catalog(
        _dialect: &pbps_mssql::Mssql,
        _conn: &mut Conn,
    ) -> Result<Option<BaselineCatalog>, DbError> {
        Ok(None)
    }
}

/// SQLite records no evidence to read, and still checks the connection.
pub(crate) struct Sqlite;

impl Feature<pbps_sqlite::dialect::Sqlite> for Sqlite {
    const PRESENT: bool = false;

    /// Does not exist on this engine: SQLite has no partitions and records no
    /// baseline handover catalog evidence.
    async fn handover_catalog(
        _dialect: &pbps_sqlite::dialect::Sqlite,
        conn: &mut Conn,
    ) -> Result<Option<BaselineCatalog>, DbError> {
        let _ = sqlite_conn(conn)?;
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::plan_session::sqlite::test_support::{TempDb, now};
    use pbps_config::DialectName;

    /// What a connection that is not PostgreSQL's says to a catalog read.
    const FOREIGN_QUERY: &str = "returning rows is not available on a SQLite connection";

    const fn present_of<E: Features>(_: &E) -> bool {
        is_present::<E>()
    }

    /// `dialect`'s answer on a SQLite file that another connection holds under
    /// an exclusive lock, so that any read of it fails.
    fn on_a_locked_file<E: Features>(dialect: &E) -> Result<Option<BaselineCatalog>, DbError> {
        let (tmp, mut conn) = TempDb::create();
        let locker =
            pbps_db::sqlite::Connection::open(tmp.path(), pbps_db::sqlite::OpenMode::ExistingOnly)
                .expect("second connection");
        locker.execute("BEGIN EXCLUSIVE", &[]).expect("lock");
        // The lock holds against this connection: a read would be seen.
        now(conn.execute("SELECT name FROM sqlite_schema")).expect_err("the file is locked");
        let answer = now(handover_catalog(dialect, &mut conn));
        locker.execute("ROLLBACK", &[]).expect("unlock");
        answer
    }

    #[test]
    fn only_postgres_records_handover_evidence() {
        assert!(is_present::<pbps_pg::Postgres>());
        assert!(!is_present::<pbps_mssql::Mssql>());
        assert!(!is_present::<pbps_sqlite::dialect::Sqlite>());

        for &dialect in DialectName::ALL {
            let present =
                pbps_cli::with_plan_dialect!(crate::dialect_for(dialect), |d| { present_of(&d) });
            assert_eq!(present, dialect == DialectName::Postgres, "{dialect:?}");
        }
    }

    #[test]
    fn postgres_reports_an_unreadable_catalog_and_never_no_evidence() {
        let (_tmp, mut conn) = TempDb::create();
        let engine = pbps_pg::Postgres::new();
        // Negative: a read that fails is not the `None` that says no evidence
        // is recorded.
        let error = now(handover_catalog(&engine, &mut conn))
            .expect_err("the catalog is read")
            .to_string();
        assert!(error.contains(FOREIGN_QUERY), "{error}");
    }

    #[test]
    fn sql_server_records_no_handover_evidence_without_reading_the_target() {
        let answer = on_a_locked_file(&pbps_mssql::Mssql).expect("nothing is read");
        assert!(answer.is_none());
        // Negative: an answer that reads cannot pass on this connection.
        on_a_locked_file(&pbps_pg::Postgres::new()).expect_err("PostgreSQL reads");
    }

    #[test]
    fn sqlite_records_no_handover_evidence_without_reading_its_file() {
        let engine = pbps_sqlite::dialect::Sqlite::default();
        let answer = on_a_locked_file(&engine).expect("nothing is read");
        assert!(answer.is_none());
        // Negative: what the file holds does not become evidence.
        let (_tmp, mut conn) = TempDb::create();
        now(conn.execute("CREATE TABLE ev (id INTEGER)")).expect("table");
        let answer = now(handover_catalog(&engine, &mut conn)).expect("still none");
        assert!(answer.is_none());
    }
}
