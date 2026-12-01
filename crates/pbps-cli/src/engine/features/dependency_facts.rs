//! The catalog dependency facts a connected plan reads (DEC-2798.46).
//!
//! They say what each module and expression the plan keeps was bound to when it
//! was created, so that the binding assessment and the narrowing of rebuild
//! candidates can leave out what an arriving name cannot move. The callers stay
//! where they are. The census called this `resolver_facts`, but
//! `rebinding::narrowed` reads it with no resolver selected.
//!
//! [`Postgres`] reads its catalog. [`Absent`] supplies none, which is not an
//! empty set of facts: the plan keeps the plan-level answer and every candidate
//! rebuild. SQL Server and SQLite select it.

use pbps_cli::resolver::server::PlanningDialect;
use pbps_db::{Conn, DbError};
use pbps_diff::resolver::FactsNeeded;
use pbps_model::resolver::DependencyFacts;

use super::Features;

/// Whether engine `E` supplies connected dependency facts.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) const fn is_present<E: Features>() -> bool {
    <E::DependencyFacts as Feature<E>>::PRESENT
}

/// Reading what the target's catalog records of what depends on what.
#[allow(async_fn_in_trait)]
pub(crate) trait Feature<E: crate::emission::Engine + PlanningDialect> {
    const PRESENT: bool;

    /// Reads connected catalog dependency facts for the lightweight binding
    /// assessment (DEC-2987.1). `Ok(None)` means this engine supplies no facts,
    /// keeping the plan-level answer (DEC-1515.1) and every candidate rebuild
    /// (DEC-2987.5). Called only when
    /// [`pbps_diff::resolver::needed_facts`] returns `Some`, for a plan a
    /// selected resolver assesses or one whose candidate rebuilds are narrowed.
    async fn dependency_facts(
        dialect: &E,
        conn: &mut Conn,
        needed: &FactsNeeded,
    ) -> Result<Option<DependencyFacts>, DbError>;
}

/// Dispatches [`Feature::dependency_facts`] from a concrete `dialect` value.
pub(crate) async fn dependency_facts<E: Features>(
    dialect: &E,
    conn: &mut Conn,
    needed: &FactsNeeded,
) -> Result<Option<DependencyFacts>, DbError> {
    E::DependencyFacts::dependency_facts(dialect, conn, needed).await
}

/// Zero-size marker for engines that supply no dependency facts. Its answer is
/// the removed provided method's.
pub(crate) struct Absent;

impl<E: crate::emission::Engine + PlanningDialect> Feature<E> for Absent {
    const PRESENT: bool = false;

    /// No facts, without reading or checking the connection.
    async fn dependency_facts(
        _dialect: &E,
        _conn: &mut Conn,
        _needed: &FactsNeeded,
    ) -> Result<Option<DependencyFacts>, DbError> {
        Ok(None)
    }
}

/// PostgreSQL reads its dependency facts from its catalog.
pub(crate) struct Postgres;

impl Feature<pbps_pg::Postgres> for Postgres {
    const PRESENT: bool = true;

    /// Reads the facts `needed` names.
    async fn dependency_facts(
        _dialect: &pbps_pg::Postgres,
        conn: &mut Conn,
        needed: &FactsNeeded,
    ) -> Result<Option<DependencyFacts>, DbError> {
        pbps_pg::resolver::facts::read(conn, needed).await.map(Some)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::plan_session::sqlite::test_support::{locked_file, now};
    use pbps_config::DialectName;
    use pbps_sqlite::dialect::Sqlite as Lite;

    const fn present_of<E: Features>(_: &E) -> bool {
        is_present::<E>()
    }

    /// [`Feature::PRESENT`] of an answer no shipped engine need select.
    fn presence<F: Feature<Lite>>() -> bool {
        F::PRESENT
    }

    fn needed() -> FactsNeeded {
        FactsNeeded {
            surfaces: Default::default(),
            arriving_names: Default::default(),
            touched_engine_named: Default::default(),
            arriving_candidates: Default::default(),
        }
    }

    /// `dialect`'s answer on a SQLite file that another connection holds under
    /// an exclusive lock, so that any read of it fails.
    fn on_a_locked_file<E: Features>(dialect: &E) -> Result<Option<DependencyFacts>, DbError> {
        let (_tmp, _locker, mut conn) = locked_file();
        now(dependency_facts(dialect, &mut conn, &needed()))
    }

    #[test]
    fn only_postgres_supplies_dependency_facts() {
        assert!(is_present::<pbps_pg::Postgres>());
        assert!(!is_present::<pbps_mssql::Mssql>());
        assert!(!is_present::<Lite>());
        assert!(!presence::<Absent>());

        for &dialect in DialectName::ALL {
            let present =
                pbps_cli::with_plan_dialect!(crate::dialect_for(dialect), |d| { present_of(&d) });
            assert_eq!(present, dialect == DialectName::Postgres, "{dialect:?}");
        }
    }

    #[test]
    fn postgres_reports_unreadable_facts_and_never_none() {
        let error = on_a_locked_file(&pbps_pg::Postgres::new())
            .expect_err("the catalog is read")
            .to_string();
        // The read opens its own transaction, in words SQLite does not take.
        // Negative: that failure is not the `None` of an engine that supplies
        // no facts.
        assert!(error.contains("opening a SQLite transaction"), "{error}");
    }

    #[test]
    fn the_other_engines_supply_no_facts_without_reading() {
        let sql_server = on_a_locked_file(&pbps_mssql::Mssql).expect("nothing is read");
        assert!(sql_server.is_none());
        let sqlite = on_a_locked_file(&Lite::default()).expect("nothing is read");
        assert!(sqlite.is_none());
        // Negative: an answer that reads cannot pass on this connection.
        on_a_locked_file(&pbps_pg::Postgres::new()).expect_err("PostgreSQL reads");
    }
}
