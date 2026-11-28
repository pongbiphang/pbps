//! Connected row-security policy dependency checks (DEC-2798.21).

use pbps_cli::resolver::server::PlanningDialect;
use pbps_db::Conn;
use pbps_diff::order::PlanView;
use pbps_model::{Change, IdsFile, Schema};

use super::Features;
use crate::engine::policy_dependents;

/// Whether engine `E` implements this feature rather than [`Absent`].
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) const fn is_present<E: Features>() -> bool {
    <E::RowSecurity as Feature<E>>::PRESENT
}

/// Checking what an approved plan releases of its row-security policies.
#[allow(async_fn_in_trait)]
pub(crate) trait Feature<E: crate::emission::Engine + PlanningDialect> {
    const PRESENT: bool;

    /// Validates the approved order against fresh catalog bindings without
    /// scheduling a newly discovered dependent into the saved plan.
    async fn refuse_policy_dependents<D: ?Sized>(
        dialect: &E,
        conn: &mut Conn,
        plan: &(dyn PlanView<D> + 'static),
        ids: &IdsFile,
        managed: &Schema,
    ) -> anyhow::Result<()>;
}

/// Dispatches [`Feature::refuse_policy_dependents`] from a concrete `dialect` value.
pub(crate) async fn refuse_policy_dependents<E: Features, D: ?Sized>(
    dialect: &E,
    conn: &mut Conn,
    plan: &(dyn PlanView<D> + 'static),
    ids: &IdsFile,
    managed: &Schema,
) -> anyhow::Result<()> {
    E::RowSecurity::refuse_policy_dependents(dialect, conn, plan, ids, managed).await
}

/// Zero-size marker for engines without modeled row-security policies.
/// Both engines' emitters refuse policy changes before the apply session.
pub(crate) struct Absent;

impl<E: crate::emission::Engine + PlanningDialect> Feature<E> for Absent {
    const PRESENT: bool = false;

    async fn refuse_policy_dependents<D: ?Sized>(
        _dialect: &E,
        _conn: &mut Conn,
        plan: &(dyn PlanView<D> + 'static),
        _ids: &IdsFile,
        _managed: &Schema,
    ) -> anyhow::Result<()> {
        let changes = pbps_dialect::PlanPayload::changes(plan);
        anyhow::ensure!(
            !changes
                .changes
                .iter()
                .any(|p| matches!(p.change, Change::Policy(_))),
            "{} has no row-security policies",
            E::NAME
        );
        Ok(())
    }
}

/// PostgreSQL's catalog check for row-security policy dependents.
pub(crate) struct Postgres;

impl Feature<pbps_pg::Postgres> for Postgres {
    const PRESENT: bool = true;

    async fn refuse_policy_dependents<D: ?Sized>(
        _dialect: &pbps_pg::Postgres,
        conn: &mut Conn,
        plan: &(dyn PlanView<D> + 'static),
        ids: &IdsFile,
        managed: &Schema,
    ) -> anyhow::Result<()> {
        let changes = pbps_dialect::PlanPayload::changes(plan);
        let found = policy_dependents(conn, changes, ids, managed).await?;
        check_policy_releases(plan, ids, &found)?;
        Ok(())
    }
}

fn check_policy_releases<D: ?Sized>(
    plan: &(dyn PlanView<D> + 'static),
    ids: &IdsFile,
    found: &crate::row_security::PolicyDependents,
) -> anyhow::Result<()> {
    let changes = pbps_dialect::PlanPayload::changes(plan);
    Ok(pbps_diff::order::row_security::check_releases(
        changes, ids, found,
    )?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::plan_session::sqlite::test_support::{TempDb, now};
    use pbps_config::DialectName;
    use pbps_model::{ChangeSet, PlanMode, PlannedChange, PolicyChange, TableName};

    const fn present_of<E: Features>(_: &E) -> bool {
        is_present::<E>()
    }

    #[test]
    fn postgres_implements_row_security_and_other_engines_declare_absent() {
        assert!(is_present::<pbps_pg::Postgres>());
        assert!(!is_present::<pbps_mssql::Mssql>());
        assert!(!is_present::<pbps_sqlite::dialect::Sqlite>());

        for &dialect in DialectName::ALL {
            let present =
                pbps_cli::with_plan_dialect!(crate::dialect_for(dialect), |d| { present_of(&d) });
            match dialect {
                DialectName::Postgres => {
                    assert!(present, "PostgreSQL must implement row_security")
                }
                DialectName::Mssql => assert!(!present, "SQL Server must declare Absent"),
                DialectName::Sqlite => assert!(!present, "SQLite must declare Absent"),
            }
        }
    }

    #[test]
    fn absent_accepts_plans_without_policy_changes() {
        let (_tmp, mut conn) = TempDb::create();
        let mssql = pbps_mssql::Mssql;
        let sqlite = pbps_sqlite::dialect::Sqlite::default();
        let empty = ChangeSet::default();
        let ids = IdsFile::default();
        let managed = Schema::default();
        let mssql_plan = crate::fixture_ordered(empty.clone(), &mssql);
        let sqlite_plan = crate::fixture_ordered(empty, &sqlite);

        now(refuse_policy_dependents(
            &mssql,
            &mut conn,
            &mssql_plan,
            &ids,
            &managed,
        ))
        .expect("SQL Server plan without policy changes");
        now(refuse_policy_dependents(
            &sqlite,
            &mut conn,
            &sqlite_plan,
            &ids,
            &managed,
        ))
        .expect("SQLite plan without policy changes");
    }

    #[test]
    fn absent_refuses_a_policy_change_naming_the_engine() {
        let (_tmp, mut conn) = TempDb::create();
        let sqlite = pbps_sqlite::dialect::Sqlite::default();
        let policy = PlannedChange::new(Change::Policy(PolicyChange::DropPolicy {
            table: TableName::new("main", "t"),
            name: "p".into(),
            policy: Default::default(),
        }));
        let plan = pbps_diff::order::singleton(policy, PlanMode::Transactional, &sqlite);

        let error = now(refuse_policy_dependents(
            &sqlite,
            &mut conn,
            &plan,
            &IdsFile::default(),
            &Schema::default(),
        ))
        .expect_err("SQLite has no row-security policies");
        assert_eq!(error.to_string(), "SQLite has no row-security policies");
    }
}
