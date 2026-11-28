//! Column collation checks and database default collation reads (DEC-2798.20).
//!
//! SQL Server models column collations against a database default (#1175):
//! planning and bootstrap refuse collations the server lacks, and apply and
//! `doctor` read the database's default collation. Engines without this feature
//! declare [`Absent`]: neutral when no column declares a collation and no
//! database default (`Ok(None)`), refusing a declared column collation naming
//! the engine.

use std::collections::BTreeSet;

use pbps_cli::resolver::server::PlanningDialect;
use pbps_db::{Conn, DbError};
use pbps_model::Schema;

use super::Features;

/// Whether engine `E` implements this feature rather than [`Absent`].
///
/// Projects through `E` so parity tests avoid `E0283` when
/// `E::ColumnCollations` normalizes to the blanket `impl<E> Feature<E> for Absent`.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) const fn is_present<E: Features>() -> bool {
    <E::ColumnCollations as Feature<E>>::PRESENT
}

/// Server-side column collation validation and database default collation read.
#[allow(async_fn_in_trait)]
pub(crate) trait Feature<E: crate::emission::Engine + PlanningDialect> {
    /// Compile-time marker read by [`is_present`] for parity tests (`true` for
    /// real implementations, `false` for [`Absent`]).
    const PRESENT: bool;

    /// Refuses a declared column collation the target does not have (#1175).
    async fn refuse_unknown(dialect: &E, conn: &mut Conn, declared: &Schema) -> anyhow::Result<()>;

    /// The connected database's default collation, where the engine's model has
    /// column collations (#1175); `None` where it has none.
    async fn database_default(dialect: &E, conn: &mut Conn) -> Result<Option<String>, DbError>;
}

/// Dispatches [`Feature::refuse_unknown`] from a concrete `dialect` value.
pub(crate) async fn refuse_unknown<E: Features>(
    dialect: &E,
    conn: &mut Conn,
    declared: &Schema,
) -> anyhow::Result<()> {
    E::ColumnCollations::refuse_unknown(dialect, conn, declared).await
}

/// Dispatches [`Feature::database_default`] from a concrete `dialect` value.
pub(crate) async fn database_default<E: Features>(
    dialect: &E,
    conn: &mut Conn,
) -> Result<Option<String>, DbError> {
    E::ColumnCollations::database_default(dialect, conn).await
}

/// Zero-size marker for engines without SQL Server's column collation model.
pub(crate) struct Absent;

impl<E: crate::emission::Engine + PlanningDialect> Feature<E> for Absent {
    const PRESENT: bool = false;

    async fn refuse_unknown(
        _dialect: &E,
        _conn: &mut Conn,
        declared: &Schema,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(
            !declared
                .tables
                .values()
                .flat_map(|t| t.columns.values())
                .any(|c| c.collation.is_some()),
            "{} has no step that checks a declared column collation against the server",
            E::NAME
        );
        Ok(())
    }

    async fn database_default(_dialect: &E, _conn: &mut Conn) -> Result<Option<String>, DbError> {
        Ok(None)
    }
}

/// SQL Server's column collation validation and database default collation read.
pub(crate) struct Mssql;

impl Feature<pbps_mssql::Mssql> for Mssql {
    const PRESENT: bool = true;

    async fn refuse_unknown(
        _dialect: &pbps_mssql::Mssql,
        conn: &mut Conn,
        declared: &Schema,
    ) -> anyhow::Result<()> {
        let names: Vec<String> = declared
            .tables
            .values()
            .flat_map(|t| t.columns.values())
            .filter_map(|c| c.collation.as_ref().map(|c| c.as_str().to_owned()))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let unknown = pbps_mssql::catalog::unknown_collations(conn, &names).await?;
        if !unknown.is_empty() {
            anyhow::bail!(
                "this server has no collation named {}; a `COLLATE` naming it would be refused \
                 mid-apply",
                unknown
                    .iter()
                    .map(|n| format!("`{n}`"))
                    .collect::<Vec<_>>()
                    .join(", ")
            );
        }
        Ok(())
    }

    async fn database_default(
        _dialect: &pbps_mssql::Mssql,
        conn: &mut Conn,
    ) -> Result<Option<String>, DbError> {
        pbps_mssql::catalog::database_collation(conn)
            .await
            .map(Some)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::plan_session::sqlite::test_support::{TempDb, now};
    use pbps_config::DialectName;
    use pbps_model::{Collation, Column, Table, TableName};

    const fn present_of<E: Features>(_: &E) -> bool {
        is_present::<E>()
    }

    #[test]
    fn mssql_implements_column_collations_and_other_engines_declare_absent() {
        assert!(is_present::<pbps_mssql::Mssql>());
        assert!(!is_present::<pbps_pg::Postgres>());
        assert!(!is_present::<pbps_sqlite::dialect::Sqlite>());

        // Exhaustive over DialectName::ALL so a fourth engine must declare its parity here.
        for &dialect in DialectName::ALL {
            let present =
                pbps_cli::with_plan_dialect!(crate::dialect_for(dialect), |d| { present_of(&d) });
            match dialect {
                DialectName::Mssql => {
                    assert!(present, "SQL Server must implement column_collations")
                }
                DialectName::Postgres => assert!(!present, "PostgreSQL must declare Absent"),
                DialectName::Sqlite => assert!(!present, "SQLite must declare Absent"),
            }
        }
    }

    #[test]
    fn absent_accepts_a_schema_without_column_collations_and_returns_no_default() {
        let (_tmp, mut conn) = TempDb::create();
        let pg = pbps_pg::Postgres::new();
        let sqlite = pbps_sqlite::dialect::Sqlite::default();
        let schema = Schema::default();

        now(refuse_unknown(&pg, &mut conn, &schema))
            .expect("Absent::refuse_unknown accepts empty schema on PostgreSQL");
        assert!(
            now(database_default(&pg, &mut conn))
                .expect("Absent::database_default succeeds on PostgreSQL")
                .is_none()
        );

        now(refuse_unknown(&sqlite, &mut conn, &schema))
            .expect("Absent::refuse_unknown accepts empty schema on SQLite");
        assert!(
            now(database_default(&sqlite, &mut conn))
                .expect("Absent::database_default succeeds on SQLite")
                .is_none()
        );
    }

    #[test]
    fn absent_refuses_a_declared_column_collation_naming_the_engine() {
        let (_tmp, mut conn) = TempDb::create();
        let pg = pbps_pg::Postgres::new();
        let sqlite = pbps_sqlite::dialect::Sqlite::default();

        let mut column = Column::new("text".parse().expect("column type"));
        column.collation = Some(Collation::new("Latin1_General_CI_AS"));
        let mut table = Table::default();
        table.columns.insert("name".into(), column);
        let mut schema = Schema::default();
        schema.tables.insert(TableName::new("app", "t"), table);

        let pg_err = now(refuse_unknown(&pg, &mut conn, &schema))
            .expect_err("PostgreSQL must refuse declared column collation")
            .to_string();
        assert!(
            pg_err.contains("PostgreSQL") && pg_err.contains("collation"),
            "{pg_err}"
        );

        let sqlite_err = now(refuse_unknown(&sqlite, &mut conn, &schema))
            .expect_err("SQLite must refuse declared column collation")
            .to_string();
        assert!(
            sqlite_err.contains("SQLite") && sqlite_err.contains("collation"),
            "{sqlite_err}"
        );
    }
}
