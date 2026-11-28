//! Cross-database dependency comparison (#2322, DEC-2798.20).
//!
//! SQL Server compares declared three-part cross-database dependencies against
//! the connected target. Engines without this feature declare [`Absent`]:
//! neutral when no dependencies are declared, refusing otherwise naming the
//! engine.

use pbps_cli::resolver::server::PlanningDialect;
use pbps_db::Conn;
use pbps_model::dependency::{Dependencies, PlannedDependencies};

use super::Features;

/// Whether engine `E` implements this feature rather than [`Absent`].
///
/// Projects through `E` so parity tests avoid `E0283` when `E::CrossDatabase`
/// normalizes to the blanket `impl<E> Feature<E> for Absent`.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) const fn is_present<E: Features>() -> bool {
    <E::CrossDatabase as Feature<E>>::PRESENT
}

/// Comparing declared cross-database dependencies against the connected target.
#[allow(async_fn_in_trait)]
pub(crate) trait Feature<E: crate::emission::Engine + PlanningDialect> {
    /// Compile-time marker read by [`is_present`] for parity tests (`true` for
    /// real implementations, `false` for [`Absent`]).
    const PRESENT: bool;

    /// Compares declared cross-database dependencies with the target.
    async fn compare(
        dialect: &E,
        conn: &mut Conn,
        declarations: &Dependencies,
    ) -> anyhow::Result<PlannedDependencies>;
}

/// Dispatches [`Feature::compare`] from a concrete `dialect` value.
pub(crate) async fn compare<E: Features>(
    dialect: &E,
    conn: &mut Conn,
    declarations: &Dependencies,
) -> anyhow::Result<PlannedDependencies> {
    E::CrossDatabase::compare(dialect, conn, declarations).await
}

/// Zero-size marker for engines without cross-database dependencies.
pub(crate) struct Absent;

impl<E: crate::emission::Engine + PlanningDialect> Feature<E> for Absent {
    const PRESENT: bool = false;

    async fn compare(
        _dialect: &E,
        _conn: &mut Conn,
        declarations: &Dependencies,
    ) -> anyhow::Result<PlannedDependencies> {
        anyhow::ensure!(
            declarations.is_empty(),
            "{} does not support cross-database dependencies",
            E::NAME
        );
        Ok(Default::default())
    }
}

/// SQL Server's cross-database dependency comparison.
pub(crate) struct Mssql;

impl Feature<pbps_mssql::Mssql> for Mssql {
    const PRESENT: bool = true;

    async fn compare(
        _dialect: &pbps_mssql::Mssql,
        conn: &mut Conn,
        declarations: &Dependencies,
    ) -> anyhow::Result<PlannedDependencies> {
        Ok(pbps_mssql::dependencies::compare(conn, declarations).await?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::plan_session::sqlite::test_support::{TempDb, now};
    use pbps_config::DialectName;
    use pbps_model::dependency::{Dependency, DependencyKind};
    use std::collections::BTreeMap;

    const fn present_of<E: Features>(_: &E) -> bool {
        is_present::<E>()
    }

    #[test]
    fn mssql_implements_cross_database_and_other_engines_declare_absent() {
        assert!(is_present::<pbps_mssql::Mssql>());
        assert!(!is_present::<pbps_pg::Postgres>());
        assert!(!is_present::<pbps_sqlite::dialect::Sqlite>());

        // Exhaustive over DialectName::ALL so a fourth engine must declare its parity here.
        for &dialect in DialectName::ALL {
            let present =
                pbps_cli::with_plan_dialect!(crate::dialect_for(dialect), |d| { present_of(&d) });
            match dialect {
                DialectName::Mssql => assert!(present, "SQL Server must implement cross_database"),
                DialectName::Postgres => assert!(!present, "PostgreSQL must declare Absent"),
                DialectName::Sqlite => assert!(!present, "SQLite must declare Absent"),
            }
        }
    }

    #[test]
    fn absent_gives_the_neutral_answer_when_no_dependencies_are_declared() {
        let (_tmp, mut conn) = TempDb::create();
        let pg = pbps_pg::Postgres::new();
        let sqlite = pbps_sqlite::dialect::Sqlite::default();
        let empty = Dependencies::default();

        assert_eq!(
            now(compare(&pg, &mut conn, &empty)).expect("PostgreSQL accepts empty dependencies"),
            PlannedDependencies::default()
        );
        assert_eq!(
            now(compare(&sqlite, &mut conn, &empty)).expect("SQLite accepts empty dependencies"),
            PlannedDependencies::default()
        );
    }

    #[test]
    fn absent_refuses_declared_dependencies_naming_the_engine() {
        let (_tmp, mut conn) = TempDb::create();
        let pg = pbps_pg::Postgres::new();
        let sqlite = pbps_sqlite::dialect::Sqlite::default();

        let mut declared = Dependencies::default();
        declared.insert(
            "other.dbo.t".parse().expect("a three-part dependency name"),
            Dependency {
                kind: DependencyKind::Table,
                columns: BTreeMap::new(),
            },
        );

        let pg_err = now(compare(&pg, &mut conn, &declared))
            .expect_err("PostgreSQL must refuse declared dependencies")
            .to_string();
        assert_eq!(
            pg_err,
            "PostgreSQL does not support cross-database dependencies"
        );

        let sqlite_err = now(compare(&sqlite, &mut conn, &declared))
            .expect_err("SQLite must refuse declared dependencies")
            .to_string();
        assert_eq!(
            sqlite_err,
            "SQLite does not support cross-database dependencies"
        );
    }
}
