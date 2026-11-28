//! SQL Server filegroup placement checks (#2813, DEC-2813.1, DEC-2798.20).
//!
//! SQL Server places tables, primary keys, unique constraints and indexes on
//! named filegroups; `plan --db` and `bootstrap` refuse filegroups the target
//! lacks, cannot write to, or would read back as the default. Other engines
//! declare [`Absent`]: their `validate` refuses `filegroup` outright, so
//! [`Absent::refuse_unknown`] asks nothing.

use pbps_cli::resolver::server::PlanningDialect;
use pbps_db::Conn;
use pbps_model::Schema;

use super::Features;

/// Whether engine `E` implements this feature rather than [`Absent`].
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) const fn is_present<E: Features>() -> bool {
    <E::Filegroups as Feature<E>>::PRESENT
}

/// Server-side validation of declared SQL Server filegroups.
#[allow(async_fn_in_trait)]
pub(crate) trait Feature<E: crate::emission::Engine + PlanningDialect> {
    const PRESENT: bool;

    /// Refuses a declared SQL Server filegroup the target cannot place the
    /// object on (#2813, DEC-2813.1).
    async fn refuse_unknown(dialect: &E, conn: &mut Conn, declared: &Schema) -> anyhow::Result<()>;
}

/// Dispatches [`Feature::refuse_unknown`] from a concrete `dialect` value.
pub(crate) async fn refuse_unknown<E: Features>(
    dialect: &E,
    conn: &mut Conn,
    declared: &Schema,
) -> anyhow::Result<()> {
    E::Filegroups::refuse_unknown(dialect, conn, declared).await
}

/// Zero-size marker for engines without SQL Server filegroups.
///
/// The other engines' `validate` refuses the `filegroup` field outright, so
/// [`Absent::refuse_unknown`] asks nothing of the target.
pub(crate) struct Absent;

impl<E: crate::emission::Engine + PlanningDialect> Feature<E> for Absent {
    const PRESENT: bool = false;

    async fn refuse_unknown(
        _dialect: &E,
        _conn: &mut Conn,
        _declared: &Schema,
    ) -> anyhow::Result<()> {
        Ok(())
    }
}

/// SQL Server's filegroup placement check.
pub(crate) struct Mssql;

impl Feature<pbps_mssql::Mssql> for Mssql {
    const PRESENT: bool = true;

    /// Refuses a declared filegroup the target cannot place the object on, by
    /// name and before any statement runs (#2813, DEC-2813.1): one it does not
    /// hold, one that is read-only, and one that is the database's default where
    /// the declaration would read back as none, which no plan could converge on.
    /// pbps never creates a filegroup, so none of these is something a later step
    /// of the plan supplies.
    async fn refuse_unknown(
        _dialect: &pbps_mssql::Mssql,
        conn: &mut Conn,
        declared: &Schema,
    ) -> anyhow::Result<()> {
        let declared = crate::engine::plan_session::mssql::declared_filegroups(declared);
        if declared.is_empty() {
            return Ok(());
        }
        // Each distinct declared name is resolved by the engine, under the
        // database's collation, so that what is accepted here is what `ON [fg]`
        // will accept.
        let mut names: Vec<&str> = declared.iter().map(|(_, fg, _)| fg.as_str()).collect();
        names.sort_unstable();
        names.dedup();
        let found = pbps_mssql::catalog::filegroups_named(conn, &names).await?;
        let held: std::collections::BTreeMap<&str, pbps_mssql::catalog::FilegroupRow> = names
            .iter()
            .copied()
            .zip(found)
            .filter_map(|(n, row)| Some((n, row?)))
            .collect();
        let problems = crate::engine::plan_session::mssql::filegroup_problems(&declared, &held);
        if !problems.is_empty() {
            anyhow::bail!("{}", problems.join("\n"));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::plan_session::sqlite::test_support::{TempDb, now};
    use pbps_config::DialectName;
    use pbps_model::{Filegroup, Table, TableName};

    const fn present_of<E: Features>(_: &E) -> bool {
        is_present::<E>()
    }

    #[test]
    fn mssql_implements_filegroups_and_other_engines_declare_absent() {
        assert!(is_present::<pbps_mssql::Mssql>());
        assert!(!is_present::<pbps_pg::Postgres>());
        assert!(!is_present::<pbps_sqlite::dialect::Sqlite>());

        // Exhaustive over DialectName::ALL so a fourth engine must declare its parity here.
        for &dialect in DialectName::ALL {
            let present =
                pbps_cli::with_plan_dialect!(crate::dialect_for(dialect), |d| { present_of(&d) });
            match dialect {
                DialectName::Mssql => assert!(present, "SQL Server must implement filegroups"),
                DialectName::Postgres => assert!(!present, "PostgreSQL must declare Absent"),
                DialectName::Sqlite => assert!(!present, "SQLite must declare Absent"),
            }
        }
    }

    #[test]
    fn absent_asks_nothing_because_dialect_validation_refuses_filegroups() {
        let (_tmp, mut conn) = TempDb::create();
        let pg = pbps_pg::Postgres::new();
        let sqlite = pbps_sqlite::dialect::Sqlite::default();

        now(refuse_unknown(&pg, &mut conn, &Schema::default()))
            .expect("Absent::refuse_unknown accepts empty schema on PostgreSQL");
        now(refuse_unknown(&sqlite, &mut conn, &Schema::default()))
            .expect("Absent::refuse_unknown accepts empty schema on SQLite");

        // Negative: even with a filegroup present on the schema, Absent asks
        // nothing because dialect validation refuses the field earlier.
        let mut with_fg = Schema::default();
        with_fg.tables.insert(
            TableName::new("app", "t"),
            Table {
                filegroup: Some(Filegroup::new("fgx")),
                ..Default::default()
            },
        );
        now(refuse_unknown(&pg, &mut conn, &with_fg))
            .expect("Absent::refuse_unknown asks nothing on PostgreSQL");
        now(refuse_unknown(&sqlite, &mut conn, &with_fg))
            .expect("Absent::refuse_unknown asks nothing on SQLite");
    }
}
