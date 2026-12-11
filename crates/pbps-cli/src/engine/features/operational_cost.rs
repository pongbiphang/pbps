//! What a plan costs the target, from the catalog's estimates (DEC-2798.44).
//!
//! `plan --db` asks it once the last pass has ordered the plan, because the
//! report names changes by position. The answer is advisory and goes to the
//! command's output, never to the saved plan: failure to measure is an
//! unavailable answer, never a refusal (ADR-0012 §3, DECISIONS 430).
//!
//! [`Postgres`] and [`Mssql`] estimate the changes each has measured, from their
//! catalogs. [`Absent`] is for an engine with no estimator, and SQLite names it:
//! it reports that there is no measurement, naming the dialect.

use pbps_cli::resolver::server::PlanningDialect;
use pbps_db::Conn;
use pbps_model::{ChangeSet, IdsFile};

use super::Features;
use crate::cost::CostReport;
use crate::engine::profile;

/// Whether engine `E` estimates a plan's cost rather than declaring [`Absent`].
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) const fn is_present<E: Features>() -> bool {
    <E::OperationalCost as Feature<E>>::PRESENT
}

/// Estimating what a plan's statements cost the target.
#[allow(async_fn_in_trait)]
pub(crate) trait Feature<E: crate::emission::Engine + PlanningDialect> {
    const PRESENT: bool;

    /// What the plan costs the target, from the catalog's estimates, once the
    /// last pass has ordered it (the report names changes by position).
    /// Failure to measure is an unavailable answer, never a refusal
    /// (ADR-0012 §3, DECISIONS 430).
    async fn operational_cost(
        dialect: &E,
        conn: &mut Conn,
        changes: &ChangeSet,
        ids: &IdsFile,
    ) -> CostReport;
}

/// Dispatches [`Feature::operational_cost`] from a concrete `dialect` value.
pub(crate) async fn operational_cost<E: Features>(
    dialect: &E,
    conn: &mut Conn,
    changes: &ChangeSet,
    ids: &IdsFile,
) -> CostReport {
    E::OperationalCost::operational_cost(dialect, conn, changes, ids).await
}

/// Zero-size marker for engines with no estimator.
pub(crate) struct Absent;

impl<E: crate::emission::Engine + PlanningDialect> Feature<E> for Absent {
    const PRESENT: bool = false;

    /// Reports no measurement, naming the dialect.
    async fn operational_cost(
        dialect: &E,
        _conn: &mut Conn,
        _changes: &ChangeSet,
        _ids: &IdsFile,
    ) -> CostReport {
        CostReport::Unavailable {
            engine: dialect.name(),
            reason: format!("operational_cost has no measurement for {}", dialect.name()),
        }
    }
}

/// PostgreSQL's estimates, of the strategy each planned statement will use.
pub(crate) struct Postgres;

impl Feature<pbps_pg::Postgres> for Postgres {
    const PRESENT: bool = true;

    /// Catalog estimates are advisory. Failure to measure is an unavailable
    /// answer, not a reason to refuse a valid plan (ADR-0012 §3, DECISIONS 430).
    async fn operational_cost(
        _dialect: &pbps_pg::Postgres,
        conn: &mut Conn,
        cs: &ChangeSet,
        ids: &IdsFile,
    ) -> CostReport {
        use crate::cost::{ChangeCost, Rows};
        let names = match pbps_model::plan_names::PlanNames::of(&cs.changes, ids) {
            Ok(names) => names,
            Err(error) => {
                return CostReport::Unavailable {
                    engine: profile::profile(conn.driver()).cost_report_engine,
                    reason: format!(
                        "operational_cost could not establish plan identities: {error}"
                    ),
                };
            }
        };
        use pbps_pg::estimate as pg;
        let mut estimates = pg::planned_estimates(&names).into_iter().peekable();
        let mut changes = Vec::with_capacity(cs.changes.len());
        for change_index in 0..cs.changes.len() {
            let Some((_, mut e)) = estimates.next_if(|(index, _)| *index == change_index) else {
                changes.push(ChangeCost::Unavailable {
                    change_index,
                    reason: "operational_cost has no measurement for this PostgreSQL change"
                        .to_owned(),
                });
                continue;
            };
            if let Err(error) = pg::against(conn, &mut e).await {
                changes.push(ChangeCost::Unavailable {
                    change_index,
                    reason: format!(
                        "operational_cost could not read PostgreSQL catalog context: {error}"
                    ),
                });
                continue;
            }
            changes.push(ChangeCost::Available {
                change_index,
                about: e.about,
                table: e.table.raw().to_string(),
                rewrite: e.rewrite.into(),
                reads: e.reads.into(),
                lock: e.lock.to_string(),
                blocks: e.lock.blocks().to_owned(),
                also_locks: e
                    .also_locks
                    .iter()
                    .map(|name| name.raw().to_string())
                    .collect(),
                rows: match e.rows {
                    Some(pg::Rows::Estimated(count)) => Rows::Estimated { count },
                    Some(pg::Rows::NeverAnalyzed) => Rows::NeverAnalyzed,
                    None => Rows::Unknown {
                        reason: e
                            .rows_unknown
                            .unwrap_or_else(|| "no catalog row estimate is available".to_owned()),
                    },
                },
            });
        }
        CostReport::Available {
            engine: "postgres",
            changes,
        }
    }
}

/// SQL Server's estimates of the changes `pbps_mssql::estimate` measures.
pub(crate) struct Mssql;

impl Feature<pbps_mssql::Mssql> for Mssql {
    const PRESENT: bool = true;

    /// Catalog estimates are advisory. Failure to measure is an unavailable
    /// answer, not a reason to refuse a valid plan (ADR-0012 §3, DECISIONS 430).
    async fn operational_cost(
        _dialect: &pbps_mssql::Mssql,
        conn: &mut Conn,
        cs: &ChangeSet,
        ids: &IdsFile,
    ) -> CostReport {
        use crate::cost::{ChangeCost, Rows};
        let names = match pbps_model::plan_names::PlanNames::of(&cs.changes, ids) {
            Ok(names) => names,
            Err(error) => {
                return CostReport::Unavailable {
                    engine: profile::profile(conn.driver()).cost_report_engine,
                    reason: format!(
                        "operational_cost could not establish plan identities: {error}"
                    ),
                };
            }
        };
        use pbps_mssql::estimate as ms;
        let mut estimates = ms::planned_estimates(&names).into_iter().peekable();
        if estimates.peek().is_none() && !cs.changes.is_empty() {
            // Says what holds without listing the measured kinds, which
            // grow (a put-back check joined them in #2563) and left the list
            // stale (#3410 review).
            return CostReport::Unavailable {
                engine: "sqlserver",
                reason:
                    "operational_cost has a SQL Server measurement for none of this plan's changes"
                        .to_owned(),
            };
        }
        let mut changes = Vec::with_capacity(cs.changes.len());
        for change_index in 0..cs.changes.len() {
            let Some((_, mut e)) = estimates.next_if(|(index, _)| *index == change_index) else {
                changes.push(ChangeCost::Unavailable {
                    change_index,
                    reason: "operational_cost has no measurement for this SQL Server change"
                        .to_owned(),
                });
                continue;
            };
            if let Err(error) = ms::against(conn, &mut e).await {
                changes.push(ChangeCost::Unavailable {
                    change_index,
                    reason: format!(
                        "operational_cost could not read SQL Server catalog context: {error}"
                    ),
                });
                continue;
            }
            changes.push(ChangeCost::Available {
                change_index,
                about: e.about,
                table: e.table.raw().to_string(),
                rewrite: e.rewrite.into(),
                reads: e.reads.into(),
                lock: e.lock.to_owned(),
                blocks: e.blocks.to_owned(),
                also_locks: Vec::new(),
                rows: match e.rows {
                    Some(count) => Rows::Estimated { count },
                    None => Rows::Unknown {
                        reason: e
                            .rows_unknown
                            .unwrap_or_else(|| "no catalog row estimate is available".to_owned()),
                    },
                },
            });
        }
        CostReport::Available {
            engine: "sqlserver",
            changes,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::plan_session::sqlite::test_support::{locked_file, now};
    use pbps_config::DialectName;
    use pbps_model::{Change, ColumnChange, ModuleChange, ModuleKind, PlannedChange};
    use pbps_sqlite::dialect::Sqlite as Lite;
    use serde_json::{Value, json};

    /// What a connection that is not a server's says to a catalog read.
    const FOREIGN_QUERY: &str = "returning rows is not available on a SQLite connection";

    const fn present_of<E: Features>(_: &E) -> bool {
        is_present::<E>()
    }

    /// A change neither server estimator measures.
    fn unmeasured() -> Change {
        Change::Module(ModuleChange::DropModule {
            id: "app.v".parse().expect("module id"),
            kind: ModuleKind::View,
        })
    }

    /// A change both server estimators measure, from the catalog.
    fn measured() -> Change {
        Change::Column(ColumnChange::AlterColumnType {
            uid: "c_aaaaaa".parse().expect("uid"),
            column: "app.t.v".parse().expect("column"),
            from: "int".parse().expect("type"),
            to: "bigint".parse().expect("type"),
            from_nullable: true,
            to_nullable: true,
            through_external_partitions: false,
            from_collation: None,
            to_collation: None,
            using: None,
        })
    }

    fn plan(changes: Vec<Change>) -> ChangeSet {
        ChangeSet {
            changes: changes.into_iter().map(PlannedChange::new).collect(),
        }
    }

    /// The identities of [`measured`]'s table and column.
    fn ids() -> IdsFile {
        IdsFile {
            tables: [(
                "t_aaaaaa".parse().expect("uid"),
                "app.t".parse().expect("table"),
            )]
            .into(),
            columns: [(
                "c_aaaaaa".parse().expect("uid"),
                "app.t.v".parse().expect("column"),
            )]
            .into(),
            ..IdsFile::default()
        }
    }

    /// Two uids for one table, which no plan's identities can be.
    fn unreadable_ids() -> IdsFile {
        let mut broken = ids();
        broken.tables.insert(
            "t_bbbbbb".parse().expect("uid"),
            "app.t".parse().expect("table"),
        );
        broken
    }

    /// `dialect`'s report on a SQLite file that another connection holds under
    /// an exclusive lock, so that any read of it fails.
    fn on_a_locked_file<E: Features>(dialect: &E, changes: &ChangeSet, ids: &IdsFile) -> Value {
        let (_tmp, _locker, mut conn) = locked_file();
        let report = now(operational_cost(dialect, &mut conn, changes, ids));
        serde_json::to_value(&report).expect("a report serializes")
    }

    /// The report of a plan whose first change is measured by nobody and whose
    /// second could not be read, as `engine` words both.
    fn assert_unmeasured_then_unread(report: &Value, engine: &str, named: &str) {
        assert_eq!(report["status"], "available", "{report}");
        assert_eq!(report["engine"], engine, "{report}");
        let changes = report["changes"].as_array().expect("changes");
        assert_eq!(changes.len(), 2, "{report}");
        assert_eq!(
            changes[0],
            json!({
                "status": "unavailable",
                "change_index": 0,
                "reason": format!("operational_cost has no measurement for this {named} change"),
            })
        );
        assert_eq!(changes[1]["status"], "unavailable", "{report}");
        assert_eq!(changes[1]["change_index"], 1, "{report}");
        let reason = changes[1]["reason"].as_str().expect("reason");
        let read = format!("operational_cost could not read {named} catalog context: ");
        assert!(
            reason.starts_with(&read) && reason.contains(FOREIGN_QUERY),
            "{reason}"
        );
    }

    #[test]
    fn only_the_server_engines_estimate_a_plans_cost() {
        assert!(is_present::<pbps_pg::Postgres>());
        assert!(is_present::<pbps_mssql::Mssql>());
        assert!(!is_present::<Lite>());

        for &dialect in DialectName::ALL {
            let present =
                pbps_cli::with_plan_dialect!(crate::dialect_for(dialect), |d| { present_of(&d) });
            assert_eq!(present, dialect != DialectName::Sqlite, "{dialect:?}");
        }
    }

    #[test]
    fn sqlite_reports_no_measurement_in_the_dialects_spelling() {
        for changes in [plan(Vec::new()), plan(vec![measured()])] {
            let report = on_a_locked_file(&Lite::default(), &changes, &ids());
            // The whole report: `sqlite`, as `plan --db` says it, and not the
            // display name.
            assert_eq!(
                report,
                json!({
                    "status": "unavailable",
                    "engine": "sqlite",
                    "reason": "operational_cost has no measurement for sqlite",
                })
            );
        }
        // Negative: an engine with an estimator does not answer this.
        let report = on_a_locked_file(&pbps_pg::Postgres::new(), &plan(Vec::new()), &ids());
        assert_eq!(report["status"], "available", "{report}");
    }

    #[test]
    fn an_estimate_without_plan_identities_is_unavailable_and_named_by_the_connection() {
        let changes = plan(vec![measured()]);
        for report in [
            on_a_locked_file(&pbps_pg::Postgres::new(), &changes, &unreadable_ids()),
            on_a_locked_file(&pbps_mssql::Mssql, &changes, &unreadable_ids()),
        ] {
            assert_eq!(report["status"], "unavailable", "{report}");
            // The engine of the connection asked, whichever estimator asks.
            assert_eq!(report["engine"], "sqlite", "{report}");
            let reason = report["reason"].as_str().expect("reason");
            assert!(
                reason.starts_with("operational_cost could not establish plan identities: "),
                "{reason}"
            );
        }
        // Negative: with readable identities the estimator goes on to the plan.
        let report = on_a_locked_file(&pbps_pg::Postgres::new(), &changes, &ids());
        assert_eq!(report["status"], "available", "{report}");
    }

    #[test]
    fn postgres_says_which_change_it_does_not_measure_and_which_it_could_not_read() {
        let engine = pbps_pg::Postgres::new();
        let report = on_a_locked_file(&engine, &plan(vec![unmeasured(), measured()]), &ids());
        assert_unmeasured_then_unread(&report, "postgres", "PostgreSQL");
        // Negative: a plan it measures nothing of is still reported change by
        // change, and an empty one reports none.
        let report = on_a_locked_file(&engine, &plan(vec![unmeasured()]), &ids());
        assert_eq!(report["status"], "available", "{report}");
        assert_eq!(report["changes"].as_array().map(Vec::len), Some(1));
        let report = on_a_locked_file(&engine, &plan(Vec::new()), &ids());
        assert_eq!(report["changes"], json!([]), "{report}");
    }

    #[test]
    fn sql_server_says_a_plan_it_measures_nothing_of_contains_none() {
        let report = on_a_locked_file(&pbps_mssql::Mssql, &plan(vec![unmeasured()]), &ids());
        assert_eq!(
            report,
            json!({
                "status": "unavailable",
                "engine": "sqlserver",
                "reason": "operational_cost has a SQL Server measurement for none of this plan's changes",
            })
        );
        // Negative: an empty plan contains nothing to say that about.
        let report = on_a_locked_file(&pbps_mssql::Mssql, &plan(Vec::new()), &ids());
        assert_eq!(
            report,
            json!({"status": "available", "engine": "sqlserver", "changes": []})
        );
    }

    #[test]
    fn sql_server_says_which_change_it_does_not_measure_and_which_it_could_not_read() {
        let changes = plan(vec![unmeasured(), measured()]);
        let report = on_a_locked_file(&pbps_mssql::Mssql, &changes, &ids());
        // Negative: with one measured change the plan is not said to contain
        // none, and the failed read stays that change's alone.
        assert_unmeasured_then_unread(&report, "sqlserver", "SQL Server");
    }
}
