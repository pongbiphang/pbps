//! Connected vetting of introduced table expressions (DEC-2798.23).

use pbps_cli::resolver::server::PlanningDialect;
use pbps_db::Conn;
use pbps_dialect::routines::RoutineAdmission;
use pbps_model::{Change, PlannedChange};

use super::Features;

/// Whether engine `E` has the connected table-expression check.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) const fn is_present<E: Features>() -> bool {
    <E::TableExpressions as Feature<E>>::PRESENT
}

/// Vets table expressions during review, before probes, and before statements.
#[allow(async_fn_in_trait)]
pub(crate) trait Feature<E: crate::emission::Engine + PlanningDialect> {
    const PRESENT: bool;

    /// Judges the expressions the plan gives a table before any probe evaluates
    /// them, and answers whether one was left unjudged.
    ///
    /// An expression that is not admitted yet, or cannot be bound before the
    /// plan creates what it uses, is left to the check just before its
    /// statement; the probes that would run it are skipped, not run unjudged.
    async fn table_sites(
        dialect: &E,
        conn: &mut Conn,
        admission: &RoutineAdmission,
        changes: &[PlannedChange],
    ) -> bool;

    /// Judges the code a table expression calls, just before the statement that
    /// introduces it, with what the plan created earlier in place, inside the
    /// caller's transaction (DEC-2563.4). A refusal carries the fix.
    async fn vet_introduced(
        dialect: &E,
        conn: &mut Conn,
        admission: &RoutineAdmission,
        change: &Change,
    ) -> anyhow::Result<()>;

    /// Reviews introduced expressions and emits notes for bindings that must wait.
    async fn review_plan_sites(
        dialect: &E,
        conn: &mut Conn,
        admission: &RoutineAdmission,
        changes: &[PlannedChange],
        on_note: &mut dyn FnMut(String),
    ) -> anyhow::Result<()>;
}

/// Dispatches [`Feature::table_sites`] from a concrete `dialect` value.
pub(crate) async fn table_sites<E: Features>(
    dialect: &E,
    conn: &mut Conn,
    admission: &RoutineAdmission,
    changes: &[PlannedChange],
) -> bool {
    E::TableExpressions::table_sites(dialect, conn, admission, changes).await
}

/// Dispatches [`Feature::vet_introduced`] from a concrete `dialect` value.
pub(crate) async fn vet_introduced<E: Features>(
    dialect: &E,
    conn: &mut Conn,
    admission: &RoutineAdmission,
    change: &Change,
) -> anyhow::Result<()> {
    E::TableExpressions::vet_introduced(dialect, conn, admission, change).await
}

/// Dispatches [`Feature::review_plan_sites`] from a concrete `dialect` value.
pub(crate) async fn review_plan_sites<E: Features>(
    dialect: &E,
    conn: &mut Conn,
    admission: &RoutineAdmission,
    changes: &[PlannedChange],
    on_note: &mut dyn FnMut(String),
) -> anyhow::Result<()> {
    E::TableExpressions::review_plan_sites(dialect, conn, admission, changes, on_note).await
}

/// The neutral apply answers and the generic planning guard for missing vetting.
pub(crate) struct Absent;

impl<E: crate::emission::Engine + PlanningDialect> Feature<E> for Absent {
    const PRESENT: bool = false;

    async fn table_sites(
        _dialect: &E,
        _conn: &mut Conn,
        _admission: &RoutineAdmission,
        _changes: &[PlannedChange],
    ) -> bool {
        false
    }

    async fn vet_introduced(
        _dialect: &E,
        _conn: &mut Conn,
        _admission: &RoutineAdmission,
        _change: &Change,
    ) -> anyhow::Result<()> {
        Ok(())
    }

    async fn review_plan_sites(
        dialect: &E,
        _conn: &mut Conn,
        _admission: &RoutineAdmission,
        changes: &[PlannedChange],
        _on_note: &mut dyn FnMut(String),
    ) -> anyhow::Result<()> {
        let engine = dialect.name();
        anyhow::ensure!(
            !changes
                .iter()
                .any(|p| pbps_model::table_expressions::carries(&p.change)),
            "{engine} has no step that binds the expressions a table gains"
        );
        Ok(())
    }
}

/// PostgreSQL binds and judges table expressions at each of the three positions.
pub(crate) struct Postgres;

impl Feature<pbps_pg::Postgres> for Postgres {
    const PRESENT: bool = true;

    async fn table_sites(
        _dialect: &pbps_pg::Postgres,
        conn: &mut Conn,
        admission: &RoutineAdmission,
        changes: &[PlannedChange],
    ) -> bool {
        let mut table_unjudged = false;
        for planned in changes {
            match vet_table_expressions(
                conn,
                admission,
                pbps_db::TransactionOwner::OwnTransaction,
                pbps_pg::table_expressions::Moment::Early,
                &planned.change,
            )
            .await
            {
                Ok(pbps_pg::table_expressions::Vetted::Admitted) => {}
                // Not judged, however it came about: refused, or unbound here.
                Ok(pbps_pg::table_expressions::Vetted::Unjudged(_)) | Err(_) => {
                    table_unjudged |= pbps_pg::table_expressions::probed(&planned.change);
                }
            }
        }
        table_unjudged
    }

    async fn vet_introduced(
        _dialect: &pbps_pg::Postgres,
        conn: &mut Conn,
        admission: &RoutineAdmission,
        change: &Change,
    ) -> anyhow::Result<()> {
        pbps_pg::table_expressions::vet_change(
            conn,
            admission,
            pbps_db::TransactionOwner::CallersTransaction,
            pbps_pg::table_expressions::Moment::Statement,
            change,
        )
        .await
        .and_then(pbps_pg::table_expressions::Vetted::admitted)
        .map_err(anyhow::Error::msg)?;
        Ok(())
    }

    async fn review_plan_sites(
        _dialect: &pbps_pg::Postgres,
        conn: &mut Conn,
        admission: &RoutineAdmission,
        changes: &[PlannedChange],
        on_note: &mut dyn FnMut(String),
    ) -> anyhow::Result<()> {
        for planned in changes {
            let Ok(pbps_pg::table_expressions::Vetted::Unjudged(notes)) = vet_table_expressions(
                conn,
                admission,
                pbps_db::TransactionOwner::OwnTransaction,
                pbps_pg::table_expressions::Moment::Early,
                &planned.change,
            )
            .await
            else {
                continue;
            };
            for note in notes {
                on_note(note);
            }
        }
        Ok(())
    }
}

/// Judges the table expressions a change introduces (DEC-2563.4).
async fn vet_table_expressions(
    conn: &mut Conn,
    admission: &pbps_dialect::routines::RoutineAdmission,
    within: pbps_db::TransactionOwner,
    moment: pbps_pg::table_expressions::Moment,
    change: &pbps_model::Change,
) -> Result<pbps_pg::table_expressions::Vetted, String> {
    pbps_pg::table_expressions::vet_change(conn, admission, within, moment, change).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::plan_session::sqlite::test_support::{TempDb, now};
    use pbps_config::DialectName;
    use pbps_model::{ColumnChange, TableName, Uid, UidKind};

    const fn present_of<E: Features>(_: &E) -> bool {
        is_present::<E>()
    }

    #[test]
    fn only_postgres_has_the_table_expression_check() {
        for &dialect in DialectName::ALL {
            let present =
                pbps_cli::with_plan_dialect!(crate::dialect_for(dialect), |d| { present_of(&d) });
            match dialect {
                DialectName::Postgres => assert!(present),
                DialectName::Mssql | DialectName::Sqlite => assert!(!present),
            }
        }
    }

    fn default_change(to: Option<&str>) -> PlannedChange {
        PlannedChange::new(Change::Column(ColumnChange::AlterColumnDefault {
            uid: Uid::derived(UidKind::Column, "app.t.a", 0),
            column: TableName::new("app", "t").column("a"),
            from: None,
            to: to.map(str::to_owned),
        }))
    }

    #[test]
    fn absent_accepts_a_plan_that_introduces_no_expression() {
        let (_tmp, mut conn) = TempDb::create();
        let dialect = pbps_mssql::Mssql;
        let admission = RoutineAdmission::default();
        let changes = [default_change(None)];
        assert!(!now(table_sites(&dialect, &mut conn, &admission, &changes)));
        now(vet_introduced(
            &dialect,
            &mut conn,
            &admission,
            &changes[0].change,
        ))
        .expect("a dropped default needs no vetting");
        now(review_plan_sites(
            &dialect,
            &mut conn,
            &admission,
            &changes,
            &mut |_| panic!("a dropped default introduces no expression"),
        ))
        .expect("the planning guard accepts a dropped default");
    }

    #[test]
    fn absent_planning_guard_refuses_an_introduced_expression_naming_the_engine() {
        let (_tmp, mut conn) = TempDb::create();
        let changes = [default_change(Some("1"))];
        let error = now(review_plan_sites(
            &pbps_mssql::Mssql,
            &mut conn,
            &RoutineAdmission::default(),
            &changes,
            &mut |_| panic!("an absent check emits no binding note"),
        ))
        .expect_err("the default planning guard must refuse a new expression");
        assert_eq!(
            error.to_string(),
            "mssql has no step that binds the expressions a table gains"
        );
    }

    #[test]
    fn postgres_reports_when_statement_vetting_cannot_read_the_binding_context() {
        let (_tmp, mut conn) = TempDb::create();
        // A SQLite connection cannot answer the PostgreSQL search-path read.
        let error = now(vet_introduced(
            &pbps_pg::Postgres::new(),
            &mut conn,
            &RoutineAdmission::default(),
            &default_change(Some("1")).change,
        ))
        .expect_err("PostgreSQL must refuse the unvetted expression");
        assert_eq!(
            error.to_string(),
            "the expressions of a table could not be vetted: its binding table could not be removed"
        );
    }
}
