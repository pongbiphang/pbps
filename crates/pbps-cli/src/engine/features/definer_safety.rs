//! Connected safety checks for routines written by a plan (DEC-2798.22).

use pbps_cli::resolver::server::PlanningDialect;
use pbps_db::Conn;
use pbps_model::{ModuleId, ModuleKind};

use super::Features;
use crate::engine::apply_session::sqlite::refuse_if;

// crate::engine::Absent describes a missing routine. This module's Absent
// describes an engine without the SECURITY DEFINER check.

/// Whether engine `E` has this check. An engine that only says why it has
/// nothing to check, or refuses the input, does not.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) const fn is_present<E: Features>() -> bool {
    <E::DefinerSafety as Feature<E>>::PRESENT
}

/// Checking the safe form of a written `SECURITY DEFINER` routine.
#[allow(async_fn_in_trait)]
pub(crate) trait Feature<E: crate::emission::Engine + PlanningDialect> {
    const PRESENT: bool;

    /// Reads routines back inside the transaction that wrote them (#322).
    async fn refuse_unsafe_definers(
        dialect: &E,
        conn: &mut Conn,
        routines: &[(ModuleId, ModuleKind)],
        absent: crate::engine::Absent,
    ) -> anyhow::Result<()>;
}

/// Dispatches [`Feature::refuse_unsafe_definers`] from a concrete `dialect` value.
pub(crate) async fn refuse_unsafe_definers<E: Features>(
    dialect: &E,
    conn: &mut Conn,
    routines: &[(ModuleId, ModuleKind)],
    absent: crate::engine::Absent,
) -> anyhow::Result<()> {
    E::DefinerSafety::refuse_unsafe_definers(dialect, conn, routines, absent).await
}

/// Zero-size marker for engines without PostgreSQL's definer safety check.
pub(crate) struct Absent;

impl<E: crate::emission::Engine + PlanningDialect> Feature<E> for Absent {
    const PRESENT: bool = false;

    async fn refuse_unsafe_definers(
        _dialect: &E,
        _conn: &mut Conn,
        _routines: &[(ModuleId, ModuleKind)],
        _absent: crate::engine::Absent,
    ) -> anyhow::Result<()> {
        Ok(())
    }
}

/// PostgreSQL's definer safety check.
pub(crate) struct Postgres;

impl Feature<pbps_pg::Postgres> for Postgres {
    const PRESENT: bool = true;

    async fn refuse_unsafe_definers(
        _dialect: &pbps_pg::Postgres,
        conn: &mut Conn,
        routines: &[(ModuleId, ModuleKind)],
        absent: crate::engine::Absent,
    ) -> anyhow::Result<()> {
        use pbps_pg::modules::DefinerPath;
        if routines.is_empty() {
            return Ok(());
        }
        let mut unsafe_ = Vec::new();
        for (id, kind) in routines {
            match pbps_pg::modules::definer_path(conn, id, *kind).await? {
                DefinerPath::Safe => {}
                DefinerPath::Absent if absent == crate::engine::Absent::NotYetCreated => {}
                DefinerPath::Absent => anyhow::bail!(
                    "{id}: this plan writes the routine, and the catalog holds no routine by \
                     that identity after its statements ran",
                    id = id.shown()
                ),
                DefinerPath::Unsafe(why) => unsafe_.push(format!("{id}: {why}", id = id.shown())),
            }
        }
        if !unsafe_.is_empty() {
            anyhow::bail!(
                "a SECURITY DEFINER routine this plan writes is not in PostgreSQL's safe form:\n  {}\n\
                 Give each one `SET search_path = <its schemas>, pg_temp` in its declaration, with \
                 pg_temp last, and plan again (DEC-322.1). Nothing has been applied; the \
                 transaction was rolled back.",
                unsafe_.join("\n  ")
            );
        }
        Ok(())
    }
}

/// SQLite refuses every stored routine input.
pub(crate) struct Sqlite;

impl Feature<pbps_sqlite::dialect::Sqlite> for Sqlite {
    const PRESENT: bool = false;

    async fn refuse_unsafe_definers(
        _dialect: &pbps_sqlite::dialect::Sqlite,
        _conn: &mut Conn,
        routines: &[(pbps_model::ModuleId, pbps_model::ModuleKind)],
        _absent: crate::engine::Absent,
    ) -> anyhow::Result<()> {
        refuse_if(
            !routines.is_empty(),
            "SQLite has no stored routines, so SECURITY DEFINER checks do not apply",
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::plan_session::sqlite::test_support::{TempDb, now};
    use pbps_config::DialectName;
    use pbps_model::TableName;

    const fn present_of<E: Features>(_: &E) -> bool {
        is_present::<E>()
    }

    #[test]
    fn only_postgres_has_the_definer_safety_check() {
        assert!(is_present::<pbps_pg::Postgres>());
        assert!(!is_present::<pbps_mssql::Mssql>());
        assert!(!is_present::<pbps_sqlite::dialect::Sqlite>());

        for &dialect in DialectName::ALL {
            let present =
                pbps_cli::with_plan_dialect!(crate::dialect_for(dialect), |d| { present_of(&d) });
            match dialect {
                DialectName::Postgres => {
                    assert!(present, "PostgreSQL must implement definer_safety")
                }
                DialectName::Mssql => assert!(!present, "SQL Server must declare Absent"),
                DialectName::Sqlite => assert!(!present, "SQLite only refuses the input"),
            }
        }
    }

    #[test]
    fn sql_server_and_sqlite_accept_empty_routine_lists() {
        let (_tmp, mut conn) = TempDb::create();
        let mssql = pbps_mssql::Mssql;
        let sqlite = pbps_sqlite::dialect::Sqlite::default();

        now(refuse_unsafe_definers(
            &mssql,
            &mut conn,
            &[],
            crate::engine::Absent::Refused,
        ))
        .expect("SQL Server plan without written routines");
        now(refuse_unsafe_definers(
            &sqlite,
            &mut conn,
            &[],
            crate::engine::Absent::Refused,
        ))
        .expect("SQLite plan without written routines");
    }

    #[test]
    fn sql_server_accepts_written_routines_without_a_safety_check() {
        let (_tmp, mut conn) = TempDb::create();
        let routines = [(
            ModuleId::Named(TableName::new("dbo", "p")),
            ModuleKind::Procedure,
        )];
        now(refuse_unsafe_definers(
            &pbps_mssql::Mssql,
            &mut conn,
            &routines,
            crate::engine::Absent::Refused,
        ))
        .expect("SQL Server writes routines without the PostgreSQL check");
    }

    #[test]
    fn sqlite_refuses_written_routines_with_its_stored_routines_message() {
        let (_tmp, mut conn) = TempDb::create();
        let routines = [(
            ModuleId::Named(TableName::new("main", "p")),
            ModuleKind::Procedure,
        )];
        let error = now(refuse_unsafe_definers(
            &pbps_sqlite::dialect::Sqlite::default(),
            &mut conn,
            &routines,
            crate::engine::Absent::Refused,
        ))
        .expect_err("SQLite refuses stored routines");
        assert_eq!(
            error.to_string(),
            "SQLite has no stored routines, so SECURITY DEFINER checks do not apply"
        );
    }
}
