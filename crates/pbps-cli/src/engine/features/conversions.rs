//! Connected vetting of recorded conversion expressions (DEC-2798.23).

use std::collections::{BTreeMap, BTreeSet};

use anyhow::Context as _;
use pbps_cli::resolver::server::PlanningDialect;
use pbps_db::Conn;
use pbps_dialect::ReadSet;
use pbps_dialect::routines::RoutineAdmission;
use pbps_model::operation::Snapshot;
use pbps_model::plan_names::PlanNames;
use pbps_model::{Change, ColumnRef, Partitions, PlannedChange};

use super::Features;
use crate::engine::apply_session::sqlite::refuse_if;

/// Whether engine `E` has the connected conversion check.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) const fn is_present<E: Features>() -> bool {
    <E::Conversions as Feature<E>>::PRESENT
}

/// Vets recorded conversions during review and before evaluation.
#[allow(async_fn_in_trait)]
pub(crate) trait Feature<E: crate::emission::Engine + PlanningDialect> {
    const PRESENT: bool;

    /// Binds and vets conversions before a probe or an `ALTER` uses them (#2331).
    async fn vet(
        dialect: &E,
        conn: &mut Conn,
        admission: &RoutineAdmission,
        changes: &[PlannedChange],
    ) -> anyhow::Result<BTreeSet<ColumnRef>>;

    /// Asks the engine what the expressions the pre-flight replays read
    /// (ADR-0021), keyed by the plan's step.
    async fn reads(
        dialect: &E,
        conn: &mut Conn,
        admission: &RoutineAdmission,
        names: &PlanNames<'_>,
        partitions: &Partitions,
        before: Option<Snapshot<'_>>,
    ) -> anyhow::Result<BTreeMap<usize, Result<ReadSet, String>>>;

    /// Reviews conversions at the planning position after guarded-drop vetting.
    async fn review_plan_sites(
        dialect: &E,
        conn: &mut Conn,
        admission: &RoutineAdmission,
        changes: &[PlannedChange],
    ) -> anyhow::Result<()>;
}

/// Dispatches [`Feature::vet`] from a concrete `dialect` value.
pub(crate) async fn vet<E: Features>(
    dialect: &E,
    conn: &mut Conn,
    admission: &RoutineAdmission,
    changes: &[PlannedChange],
) -> anyhow::Result<BTreeSet<ColumnRef>> {
    E::Conversions::vet(dialect, conn, admission, changes).await
}

/// Dispatches [`Feature::reads`] from a concrete `dialect` value.
pub(crate) async fn reads<E: Features>(
    dialect: &E,
    conn: &mut Conn,
    admission: &RoutineAdmission,
    names: &PlanNames<'_>,
    partitions: &Partitions,
    before: Option<Snapshot<'_>>,
) -> anyhow::Result<BTreeMap<usize, Result<ReadSet, String>>> {
    E::Conversions::reads(dialect, conn, admission, names, partitions, before).await
}

/// Dispatches [`Feature::review_plan_sites`] from a concrete `dialect` value.
pub(crate) async fn review_plan_sites<E: Features>(
    dialect: &E,
    conn: &mut Conn,
    admission: &RoutineAdmission,
    changes: &[PlannedChange],
) -> anyhow::Result<()> {
    E::Conversions::review_plan_sites(dialect, conn, admission, changes).await
}

/// The neutral apply answer and the generic planning guard for missing vetting.
pub(crate) struct Absent;

impl<E: crate::emission::Engine + PlanningDialect> Feature<E> for Absent {
    const PRESENT: bool = false;

    async fn vet(
        _dialect: &E,
        _conn: &mut Conn,
        _admission: &RoutineAdmission,
        _changes: &[PlannedChange],
    ) -> anyhow::Result<BTreeSet<ColumnRef>> {
        Ok(BTreeSet::new())
    }

    async fn reads(
        _dialect: &E,
        _conn: &mut Conn,
        _admission: &RoutineAdmission,
        _names: &PlanNames<'_>,
        _partitions: &Partitions,
        _before: Option<Snapshot<'_>>,
    ) -> anyhow::Result<BTreeMap<usize, Result<ReadSet, String>>> {
        Ok(BTreeMap::new())
    }

    async fn review_plan_sites(
        dialect: &E,
        _conn: &mut Conn,
        _admission: &RoutineAdmission,
        changes: &[PlannedChange],
    ) -> anyhow::Result<()> {
        let engine = dialect.name();
        anyhow::ensure!(
            !changes.iter().any(|p| matches!(
                p.change,
                pbps_model::Change::Column(pbps_model::ColumnChange::AlterColumnType {
                    using: Some(_),
                    ..
                })
            )),
            "{engine} has no step that vets a recorded conversion's expression"
        );
        Ok(())
    }
}

/// PostgreSQL binds and vets recorded conversion expressions.
pub(crate) struct Postgres;

impl Feature<pbps_pg::Postgres> for Postgres {
    const PRESENT: bool = true;

    async fn vet(
        _dialect: &pbps_pg::Postgres,
        conn: &mut Conn,
        admission: &RoutineAdmission,
        changes: &[PlannedChange],
    ) -> anyhow::Result<BTreeSet<ColumnRef>> {
        let mut immutable = std::collections::BTreeSet::new();
        for planned in changes {
            let pbps_model::Change::Column(pbps_model::ColumnChange::AlterColumnType {
                column,
                from,
                to,
                using: Some(using),
                ..
            }) = &planned.change
            else {
                continue;
            };
            if pbps_pg::input_path::vet_conversion_for_probe(
                conn, admission, column, from, to, using,
            )
            .await
            .map_err(|why| anyhow::anyhow!("{why}"))?
            {
                immutable.insert(column.clone());
            }
        }
        Ok(immutable)
    }

    async fn reads(
        _dialect: &pbps_pg::Postgres,
        conn: &mut Conn,
        admission: &RoutineAdmission,
        names: &PlanNames<'_>,
        partitions: &Partitions,
        before: Option<Snapshot<'_>>,
    ) -> anyhow::Result<BTreeMap<usize, Result<ReadSet, String>>> {
        pbps_pg::ask_reads(conn, admission, names, partitions, before)
            .await
            .context("could not open or close the transaction a read set is asked in")
    }

    async fn review_plan_sites(
        dialect: &pbps_pg::Postgres,
        conn: &mut Conn,
        admission: &RoutineAdmission,
        changes: &[PlannedChange],
    ) -> anyhow::Result<()> {
        // A conversion is judged at apply, before its first evaluation
        // (DEC-2331.1). Here it only tells which routines the review admits, so
        // the plan can show and pin them; a refusal waits for apply, which
        // judges it again, and a routine missed here fails closed there.
        let _ = Self::vet(dialect, conn, admission, changes).await;
        Ok(())
    }
}

/// SQLite preserves its refusal of recorded `USING` expressions.
pub(crate) struct Sqlite;

impl Feature<pbps_sqlite::dialect::Sqlite> for Sqlite {
    const PRESENT: bool = false;

    async fn vet(
        _dialect: &pbps_sqlite::dialect::Sqlite,
        _conn: &mut Conn,
        _admission: &RoutineAdmission,
        changes: &[PlannedChange],
    ) -> anyhow::Result<BTreeSet<ColumnRef>> {
        let uses = changes.iter().any(|p| {
            matches!(
                p.change,
                Change::Column(pbps_model::ColumnChange::AlterColumnType { using: Some(_), .. })
            )
        });
        refuse_if(
            uses,
            "SQLite does not support recorded `USING` conversion expressions",
        )?;
        Ok(BTreeSet::new())
    }

    async fn reads(
        _dialect: &pbps_sqlite::dialect::Sqlite,
        _conn: &mut Conn,
        _admission: &RoutineAdmission,
        _names: &PlanNames<'_>,
        _partitions: &Partitions,
        _before: Option<Snapshot<'_>>,
    ) -> anyhow::Result<BTreeMap<usize, Result<ReadSet, String>>> {
        Ok(BTreeMap::new())
    }

    async fn review_plan_sites(
        dialect: &pbps_sqlite::dialect::Sqlite,
        conn: &mut Conn,
        admission: &RoutineAdmission,
        changes: &[PlannedChange],
    ) -> anyhow::Result<()> {
        Self::vet(dialect, conn, admission, changes).await?;
        Ok(())
    }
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
    fn only_postgres_has_the_conversion_check() {
        for &dialect in DialectName::ALL {
            let present =
                pbps_cli::with_plan_dialect!(crate::dialect_for(dialect), |d| { present_of(&d) });
            match dialect {
                DialectName::Postgres => assert!(present),
                DialectName::Mssql | DialectName::Sqlite => assert!(!present),
            }
        }
    }

    fn retype(using: Option<&str>) -> PlannedChange {
        PlannedChange::new(Change::Column(ColumnChange::AlterColumnType {
            uid: Uid::derived(UidKind::Column, "app.t.a", 0),
            column: TableName::new("app", "t").column("a"),
            from: "integer".parse().expect("type"),
            to: "bigint".parse().expect("type"),
            from_nullable: true,
            to_nullable: true,
            from_collation: None,
            to_collation: None,
            through_external_partitions: false,
            using: using.map(str::to_owned),
        }))
    }

    #[test]
    fn absent_accepts_a_retype_without_a_recorded_conversion() {
        let (_tmp, mut conn) = TempDb::create();
        let dialect = pbps_mssql::Mssql;
        let admission = RoutineAdmission::default();
        let changes = [retype(None)];
        assert!(
            now(vet(&dialect, &mut conn, &admission, &changes))
                .expect("no conversions to vet")
                .is_empty()
        );
        now(review_plan_sites(&dialect, &mut conn, &admission, &changes))
            .expect("the planning guard accepts a plain retype");
    }

    #[test]
    fn absent_planning_guard_refuses_a_recorded_conversion_naming_the_engine() {
        let (_tmp, mut conn) = TempDb::create();
        let changes = [retype(Some("a::bigint"))];
        let dialect = pbps_mssql::Mssql;
        let admission = RoutineAdmission::default();
        assert!(
            now(vet(&dialect, &mut conn, &admission, &changes))
                .expect("SQL Server's apply answer is empty even for this input")
                .is_empty()
        );
        let error = now(review_plan_sites(&dialect, &mut conn, &admission, &changes))
            .expect_err("the default planning guard must refuse a conversion");
        assert_eq!(
            error.to_string(),
            "mssql has no step that vets a recorded conversion's expression"
        );
    }

    #[test]
    fn sqlite_refuses_recorded_using_with_the_same_message_at_both_positions() {
        let (_tmp, mut conn) = TempDb::create();
        let dialect = pbps_sqlite::dialect::Sqlite::default();
        let admission = RoutineAdmission::default();
        let changes = [retype(Some("a::bigint"))];
        let apply = now(vet(&dialect, &mut conn, &admission, &changes))
            .expect_err("SQLite apply must refuse a recorded conversion");
        let plan = now(review_plan_sites(&dialect, &mut conn, &admission, &changes))
            .expect_err("SQLite planning must refuse a recorded conversion");
        let expected = "SQLite does not support recorded `USING` conversion expressions";
        assert_eq!(apply.to_string(), expected);
        assert_eq!(plan.to_string(), expected);
    }

    #[test]
    fn postgres_refuses_unbalanced_conversion_at_apply_and_defers_it_during_review() {
        let (_tmp, mut conn) = TempDb::create();
        let dialect = pbps_pg::Postgres::new();
        let admission = RoutineAdmission::default();
        let changes = [retype(Some("(a"))];
        let error = now(vet(&dialect, &mut conn, &admission, &changes))
            .expect_err("PostgreSQL apply must refuse the unbalanced expression");
        assert_eq!(
            error.to_string(),
            "the conversion of app.t.a has unbalanced parentheses; write one complete expression \
             and re-record with `pbps convert app.t.a --using -`"
        );
        now(review_plan_sites(&dialect, &mut conn, &admission, &changes))
            .expect("PostgreSQL planning defers binding errors to apply");
    }
}
