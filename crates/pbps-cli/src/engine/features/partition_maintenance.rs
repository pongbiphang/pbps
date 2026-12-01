//! The partitioned parents another tool maintains (DEC-2798.42).
//!
//! `pull` and `init --from` declare the partitions of such a parent as external
//! and leave them, and the tool's template table, out of what they write
//! (#1533, DEC-1533.1). The catalog does not say who made a partition, so the
//! engine is asked which parents a tool it knows maintains. [`crate::adopt`]
//! decides what to leave out, and adds the parents the operator names.
//!
//! [`Postgres`] reads pg_partman's catalog. [`Mssql`] and [`Sqlite`] have no
//! such tool and answer that no parent is maintained. SQLite's answer first
//! refuses a connection that is not to a SQLite file, so the two differ and the
//! module has no `Absent`.

use anyhow::Context as _;
use pbps_cli::resolver::server::PlanningDialect;
use pbps_db::Conn;
use pbps_model::TableName;

use super::Features;
use crate::engine::plan_session::sqlite::sqlite_conn;

/// Whether engine `E` reads a partition tool's catalog. An engine that only
/// answers that no parent is maintained does not.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) const fn is_present<E: Features>() -> bool {
    <E::PartitionMaintenance as Feature<E>>::PRESENT
}

/// One partitioned parent another tool maintains, and the template table that
/// tool keeps beside its own catalog (#1533, DEC-1533.1). The engine's own type
/// stops at the answer that read it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MaintainedParent {
    pub parent: TableName,
    pub template: Option<TableName>,
}

/// Reading the parents another tool maintains.
#[allow(async_fn_in_trait)]
pub(crate) trait Feature<E: crate::emission::Engine + PlanningDialect> {
    const PRESENT: bool;

    /// The partitioned parents another tool maintains, which `pull` and
    /// `init --from` declare with external partitions (#1533, DEC-1533.1).
    /// Not a step of the planning pipeline: one read connection, no lock and no
    /// write, so it takes no plan state.
    ///
    /// An engine without such a tool installed answers an empty list. A tool
    /// that is installed and whose catalog cannot be read is this method's
    /// error, in words that say what to grant: it is not "no parent is
    /// maintained", and neutral code cannot tell the two apart from a list.
    /// Required, so an engine that has not been asked is not taken for one that
    /// has nothing to report.
    async fn maintained_partitions(
        dialect: &E,
        conn: &mut Conn,
    ) -> anyhow::Result<Vec<MaintainedParent>>;
}

/// Dispatches [`Feature::maintained_partitions`] from a concrete `dialect` value.
pub(crate) async fn maintained_partitions<E: Features>(
    dialect: &E,
    conn: &mut Conn,
) -> anyhow::Result<Vec<MaintainedParent>> {
    E::PartitionMaintenance::maintained_partitions(dialect, conn).await
}

/// PostgreSQL's maintained parents are pg_partman's.
pub(crate) struct Postgres;

impl Feature<pbps_pg::Postgres> for Postgres {
    const PRESENT: bool = true;

    /// Reads pg_partman's catalog where the extension is installed.
    async fn maintained_partitions(
        _dialect: &pbps_pg::Postgres,
        conn: &mut Conn,
    ) -> anyhow::Result<Vec<MaintainedParent>> {
        let Some(schema) = pbps_pg::partman::schema(conn).await? else {
            return Ok(Vec::new());
        };
        let maintained = pbps_pg::partman::maintained(conn, &schema)
            .await
            .with_context(|| {
                format!(
                    "pg_partman is installed in schema `{schema}`, and its `part_config` cannot \
                     be read as this role, so pull cannot tell which parents' partitions it \
                     makes; grant USAGE on schema `{schema}` and SELECT on \
                     `{schema}.part_config`, then pull again"
                )
            })?;
        Ok(maintained
            .into_iter()
            .map(|m| MaintainedParent {
                parent: m.parent,
                template: m.template,
            })
            .collect())
    }
}

/// SQL Server has no partition tool to read.
pub(crate) struct Mssql;

impl Feature<pbps_mssql::Mssql> for Mssql {
    const PRESENT: bool = false;

    /// SQL Server has no tool that creates partitions for a parent, and no
    /// partitioned table in this model.
    async fn maintained_partitions(
        _dialect: &pbps_mssql::Mssql,
        _conn: &mut Conn,
    ) -> anyhow::Result<Vec<MaintainedParent>> {
        Ok(Vec::new())
    }
}

/// SQLite has no partition tool to read, and still checks the connection.
pub(crate) struct Sqlite;

impl Feature<pbps_sqlite::dialect::Sqlite> for Sqlite {
    const PRESENT: bool = false;

    /// SQLite has no partitioned tables and no partition-maintenance tool.
    async fn maintained_partitions(
        _dialect: &pbps_sqlite::dialect::Sqlite,
        conn: &mut Conn,
    ) -> anyhow::Result<Vec<MaintainedParent>> {
        let _ = sqlite_conn(conn)?;
        Ok(Vec::new())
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
    fn on_a_locked_file<E: Features>(dialect: &E) -> anyhow::Result<Vec<MaintainedParent>> {
        let (tmp, mut conn) = TempDb::create();
        let locker =
            pbps_db::sqlite::Connection::open(tmp.path(), pbps_db::sqlite::OpenMode::ExistingOnly)
                .expect("second connection");
        locker.execute("BEGIN EXCLUSIVE", &[]).expect("lock");
        // The lock holds against this connection: a read would be seen.
        now(conn.execute("SELECT name FROM sqlite_schema")).expect_err("the file is locked");
        let answer = now(maintained_partitions(dialect, &mut conn));
        locker.execute("ROLLBACK", &[]).expect("unlock");
        answer
    }

    #[test]
    fn only_postgres_reads_a_partition_tools_catalog() {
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
    fn postgres_reports_an_unreadable_catalog_and_never_an_empty_list() {
        let (_tmp, mut conn) = TempDb::create();
        let engine = pbps_pg::Postgres::new();
        let error = now(maintained_partitions(&engine, &mut conn))
            .expect_err("a catalog that cannot be read is not `nothing is maintained`")
            .to_string();
        assert!(error.contains(FOREIGN_QUERY), "{error}");
        // Negative: the read that fails is the extension's own. The grant
        // message is for `part_config`, which was never reached.
        assert!(!error.contains("grant USAGE"), "{error}");
    }

    #[test]
    fn sql_server_reports_no_maintained_parent_without_reading_the_target() {
        let answer = on_a_locked_file(&pbps_mssql::Mssql).expect("nothing is read");
        assert!(answer.is_empty(), "{answer:?}");
        // Negative: an answer that reads cannot pass on this connection.
        on_a_locked_file(&pbps_pg::Postgres::new()).expect_err("PostgreSQL reads");
    }

    #[test]
    fn sqlite_reports_no_maintained_parent_without_reading_its_file() {
        let engine = pbps_sqlite::dialect::Sqlite::default();
        let answer = on_a_locked_file(&engine).expect("nothing is read");
        assert!(answer.is_empty(), "{answer:?}");
        // Negative: a table named as pg_partman's catalog is does not make a
        // parent maintained.
        let (_tmp, mut conn) = TempDb::create();
        now(conn.execute("CREATE TABLE part_config (parent_table TEXT)")).expect("table");
        now(conn.execute("INSERT INTO part_config VALUES ('main.ev')")).expect("row");
        let answer = now(maintained_partitions(&engine, &mut conn)).expect("still nothing");
        assert!(answer.is_empty(), "{answer:?}");
    }
}
