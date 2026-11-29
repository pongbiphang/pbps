//! Connected presence and rename evidence for cluster roles (DEC-2798.25).

use std::collections::{BTreeMap, BTreeSet};

use pbps_cli::resolver::server::PlanningDialect;
use pbps_db::Conn;
use pbps_model::{IdsFile, RoleName, Schema};

use super::Features;
use crate::engine::apply_session::sqlite::refuse_if;
use crate::engine::plan_session::defaults::not_applicable;
use crate::engine::{ConnectedCheck, ExternalRoleRenames};

/// Whether engine `E` checks cluster roles.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) const fn is_present<E: Features>() -> bool {
    <E::ClusterRoles as Feature<E>>::PRESENT
}

/// Reads cluster roles and proves presence and completed renames.
#[allow(async_fn_in_trait)]
pub(crate) trait Feature<E: crate::emission::Engine + PlanningDialect> {
    const PRESENT: bool;

    /// Which of `named` the engine's cluster no longer has, in the order the
    /// names come. The refusal that prints them is
    /// [`Self::refuse_missing_cluster_roles`].
    ///
    /// Required: an engine whose roles belong to a cluster must ask it, and an
    /// empty answer from one never asked would read as "every role exists".
    async fn absent_cluster_roles(
        conn: &mut Conn,
        named: &BTreeSet<RoleName>,
    ) -> anyhow::Result<Vec<RoleName>>;

    /// Refuses the cluster roles a bootstrap's plan names that the cluster no
    /// longer has. Bootstrap can build database roles, but a cluster role must
    /// already exist and still exist when its successful snapshot is recorded.
    /// Required: an engine that was never asked must not read as one whose
    /// roles are all the database's own.
    fn refuse_missing_cluster_roles(missing: &[RoleName]) -> anyhow::Result<()>;

    /// Cluster-owned identities move before pbps plans their database grants;
    /// the rename evidence this reads is the engine's. Required: an engine that
    /// was never asked must not read as one with no role to move.
    ///
    /// Confirms, per external cluster-role rename the declarations make, that
    /// the rename is complete. The pipeline uses the renames; the row is kept
    /// for the position inside the planning transaction that repeats the step.
    ///
    /// Neutral (and `not_applicable`) when no role is renamed; refuses when
    /// one is and the engine has no step for it.
    async fn external_role_renames(
        conn: &mut Conn,
        recorded: &IdsFile,
        declared: &IdsFile,
    ) -> anyhow::Result<ExternalRoleRenames>;

    /// Reconciles incoming and renamed cluster roles against the read the
    /// baseline checksum was computed from, inserting what it found into
    /// `expected`. Not an `async fn`: it asks no further question of the
    /// database, by design (a second query could approve a role that arrived
    /// after the read).
    ///
    /// `not_applicable` when no role is incoming or renamed; refuses when one
    /// is and the engine has no step to check it exists.
    fn reconcile_cluster_roles(
        recorded: &IdsFile,
        queried: &IdsFile,
        renames: &BTreeMap<RoleName, RoleName>,
        live: &Schema,
        expected: &mut Schema,
    ) -> anyhow::Result<ConnectedCheck>;
}

/// Dispatches [`Feature::absent_cluster_roles`] from a concrete `dialect` value.
pub(crate) async fn absent_cluster_roles<E: Features>(
    _dialect: &E,
    conn: &mut Conn,
    named: &BTreeSet<RoleName>,
) -> anyhow::Result<Vec<RoleName>> {
    <E::ClusterRoles as Feature<E>>::absent_cluster_roles(conn, named).await
}

/// Dispatches [`Feature::refuse_missing_cluster_roles`] from a concrete `dialect` value.
pub(crate) fn refuse_missing_cluster_roles<E: Features>(
    _dialect: &E,
    missing: &[RoleName],
) -> anyhow::Result<()> {
    <E::ClusterRoles as Feature<E>>::refuse_missing_cluster_roles(missing)
}

/// Dispatches [`Feature::external_role_renames`] from a concrete `dialect` value.
pub(crate) async fn external_role_renames<E: Features>(
    _dialect: &E,
    conn: &mut Conn,
    recorded: &IdsFile,
    declared: &IdsFile,
) -> anyhow::Result<ExternalRoleRenames> {
    <E::ClusterRoles as Feature<E>>::external_role_renames(conn, recorded, declared).await
}

/// Dispatches [`Feature::reconcile_cluster_roles`] from a concrete `dialect` value.
pub(crate) fn reconcile_cluster_roles<E: Features>(
    _dialect: &E,
    recorded: &IdsFile,
    queried: &IdsFile,
    renames: &BTreeMap<RoleName, RoleName>,
    live: &Schema,
    expected: &mut Schema,
) -> anyhow::Result<ConnectedCheck> {
    <E::ClusterRoles as Feature<E>>::reconcile_cluster_roles(
        recorded, queried, renames, live, expected,
    )
}

/// PostgreSQL reads cluster roles and reconciles the baseline.
pub(crate) struct Postgres;

impl Feature<pbps_pg::Postgres> for Postgres {
    const PRESENT: bool = true;

    /// PostgreSQL's roles belong to the cluster, so they are asked.
    async fn absent_cluster_roles(
        conn: &mut Conn,
        named: &BTreeSet<RoleName>,
    ) -> anyhow::Result<Vec<RoleName>> {
        Ok(pbps_pg::roles::missing_roles(conn, &named.iter().collect()).await?)
    }

    fn refuse_missing_cluster_roles(missing: &[RoleName]) -> anyhow::Result<()> {
        if !missing.is_empty() {
            anyhow::bail!(
                "{}",
                missing
                    .iter()
                    .map(|name| pbps_pg::roles::refuse_missing(name).to_string())
                    .collect::<Vec<_>>()
                    .join("\n")
            );
        }
        Ok(())
    }

    async fn external_role_renames(
        conn: &mut Conn,
        recorded: &IdsFile,
        declared: &IdsFile,
    ) -> anyhow::Result<ExternalRoleRenames> {
        let mut renames = BTreeMap::new();
        for (from, to) in recorded.role_renames(declared) {
            let evidence = pbps_pg::roles::rename_evidence(conn, from, to).await?;
            require_completed_rename(from, to, evidence)?;
            renames.insert(from.clone(), to.clone());
        }
        let check = ConnectedCheck {
            name: "rename_evidence",
            engine: "PostgreSQL",
            status: "passed",
            message: format!(
                "{} external cluster-role rename(s) confirmed complete",
                renames.len()
            ),
        };
        Ok(ExternalRoleRenames { renames, check })
    }

    /// Reconcile only incoming and renamed cluster roles against the same read
    /// used for the baseline checksum. A second presence query could approve a
    /// role that arrived after that read, while the saved baseline still lacks
    /// it.
    fn reconcile_cluster_roles(
        recorded: &IdsFile,
        queried: &IdsFile,
        renames: &BTreeMap<RoleName, RoleName>,
        live: &Schema,
        expected: &mut Schema,
    ) -> anyhow::Result<ConnectedCheck> {
        let mut checked = 0;
        for to in queried.roles.values().filter(|name| {
            renames.values().any(|to| to == *name)
                || !recorded.roles.values().any(|old| old == *name)
        }) {
            let Some(role) = live.roles.get(to) else {
                anyhow::bail!(
                    "missing_roles (PostgreSQL): declared cluster role `{to}` is missing; create or rename it first, then plan again",
                    to = to.shown(),
                );
            };
            expected.roles.insert(to.clone(), role.clone());
            checked += 1;
        }
        Ok(ConnectedCheck {
            name: "missing_roles",
            engine: "PostgreSQL",
            status: "passed",
            message: format!(
                "{checked} incoming or renamed cluster role(s) present in the queried baseline"
            ),
        })
    }
}

fn require_completed_rename(
    from: &RoleName,
    to: &RoleName,
    evidence: pbps_pg::roles::RenameEvidence,
) -> anyhow::Result<()> {
    if let Some(error) = pbps_pg::roles::refuse_rename(from, to, evidence) {
        anyhow::bail!("rename_evidence (PostgreSQL): {error}");
    }
    Ok(())
}

/// SQL Server reports that database roles are handled by its typed plan.
pub(crate) struct Mssql;

impl Feature<pbps_mssql::Mssql> for Mssql {
    const PRESENT: bool = false;

    /// SQL Server's roles and users are the database's own, so there is no
    /// cluster to ask (DEC-2379.3).
    async fn absent_cluster_roles(
        _conn: &mut Conn,
        _named: &BTreeSet<RoleName>,
    ) -> anyhow::Result<Vec<RoleName>> {
        Ok(Vec::new())
    }

    /// Missing database roles are created by the SQL Server typed plan, and no
    /// role of this engine belongs to a cluster.
    fn refuse_missing_cluster_roles(_missing: &[RoleName]) -> anyhow::Result<()> {
        Ok(())
    }

    async fn external_role_renames(
        _conn: &mut Conn,
        _recorded: &IdsFile,
        _declared: &IdsFile,
    ) -> anyhow::Result<ExternalRoleRenames> {
        Ok(ExternalRoleRenames {
            renames: BTreeMap::new(),
            check: ConnectedCheck {
                name: "rename_evidence",
                engine: "SQL Server",
                status: "not_applicable",
                message: "SQL Server renames database roles through the typed plan; external cluster-role rename evidence does not apply".into(),
            },
        })
    }

    fn reconcile_cluster_roles(
        _recorded: &IdsFile,
        _queried: &IdsFile,
        _renames: &BTreeMap<RoleName, RoleName>,
        _live: &Schema,
        _expected: &mut Schema,
    ) -> anyhow::Result<ConnectedCheck> {
        Ok(ConnectedCheck {
            name: "missing_roles",
            engine: "SQL Server",
            status: "not_applicable",
            message: "SQL Server creates and renames database roles through the typed plan; the external cluster-role presence check does not apply".into(),
        })
    }
}

/// SQLite accepts plans without cluster roles and refuses inputs that need them.
pub(crate) struct Sqlite;

impl Feature<pbps_sqlite::dialect::Sqlite> for Sqlite {
    const PRESENT: bool = false;

    /// Does not exist on this engine: SQLite has no cluster roles; refuses if
    /// any are named.
    async fn absent_cluster_roles(
        _conn: &mut Conn,
        named: &BTreeSet<RoleName>,
    ) -> anyhow::Result<Vec<RoleName>> {
        refuse_if(!named.is_empty(), "SQLite has no cluster roles")?;
        Ok(Vec::new())
    }

    /// Does not exist on this engine: SQLite has no cluster roles; refuses if
    /// any are missing.
    fn refuse_missing_cluster_roles(missing: &[RoleName]) -> anyhow::Result<()> {
        refuse_if(!missing.is_empty(), "SQLite has no cluster roles")
    }

    async fn external_role_renames(
        _conn: &mut Conn,
        recorded: &IdsFile,
        declared: &IdsFile,
    ) -> anyhow::Result<ExternalRoleRenames> {
        let engine = "SQLite";
        anyhow::ensure!(
            recorded.role_renames(declared).next().is_none(),
            "rename_evidence: {engine} has no step that confirms an external cluster-role rename"
        );
        Ok(ExternalRoleRenames {
            renames: BTreeMap::new(),
            check: not_applicable(
                engine,
                "rename_evidence",
                "no external cluster-role rename is declared",
            ),
        })
    }

    fn reconcile_cluster_roles(
        recorded: &IdsFile,
        queried: &IdsFile,
        renames: &BTreeMap<RoleName, RoleName>,
        _live: &Schema,
        _expected: &mut Schema,
    ) -> anyhow::Result<ConnectedCheck> {
        let engine = "SQLite";
        anyhow::ensure!(
            !queried.roles.values().any(|name| {
                renames.values().any(|to| to == name)
                    || !recorded.roles.values().any(|old| old == name)
            }),
            "missing_roles: {engine} has no step that checks that a declared cluster role exists"
        );
        Ok(not_applicable(
            engine,
            "missing_roles",
            "no cluster role is incoming or renamed",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::plan_session::sqlite::test_support::{TempDb, now};
    use pbps_model::{Uid, UidKind};
    use pbps_pg::roles::RenameEvidence;

    #[test]
    fn only_postgres_checks_cluster_roles() {
        assert!(is_present::<pbps_pg::Postgres>());
        assert!(!is_present::<pbps_mssql::Mssql>());
        assert!(!is_present::<pbps_sqlite::dialect::Sqlite>());
    }

    fn role_ids(name: &str) -> IdsFile {
        let mut ids = IdsFile::default();
        ids.roles
            .insert(Uid::derived(UidKind::Role, "role", 0), RoleName::new(name));
        ids
    }

    fn check_fields(check: &ConnectedCheck) -> (&str, &str, &str, &str) {
        (check.name, check.engine, check.status, &check.message)
    }

    fn check_no_cluster_roles<E: Features>(
        dialect: &E,
        conn: &mut Conn,
    ) -> (ConnectedCheck, ConnectedCheck) {
        let ids = IdsFile::default();
        let absent =
            now(absent_cluster_roles(dialect, conn, &BTreeSet::new())).expect("no names to check");
        assert!(absent.is_empty());
        refuse_missing_cluster_roles(dialect, &absent).expect("no missing roles");
        let external =
            now(external_role_renames(dialect, conn, &ids, &ids)).expect("no rename to check");
        assert!(external.renames.is_empty());
        let reconciled = reconcile_cluster_roles(
            dialect,
            &ids,
            &ids,
            &external.renames,
            &Schema::default(),
            &mut Schema::default(),
        )
        .expect("no incoming roles to reconcile");
        (external.check, reconciled)
    }

    #[test]
    fn postgres_passes_an_empty_cluster_role_check() {
        let (_tmp, mut conn) = TempDb::create();
        let (rename, presence) = check_no_cluster_roles(&pbps_pg::Postgres::new(), &mut conn);
        assert_eq!(
            check_fields(&rename),
            (
                "rename_evidence",
                "PostgreSQL",
                "passed",
                "0 external cluster-role rename(s) confirmed complete",
            )
        );
        assert_eq!(
            check_fields(&presence),
            (
                "missing_roles",
                "PostgreSQL",
                "passed",
                "0 incoming or renamed cluster role(s) present in the queried baseline",
            )
        );
    }

    #[test]
    fn sql_server_reports_that_the_typed_plan_handles_roles() {
        let (_tmp, mut conn) = TempDb::create();
        let dialect = pbps_mssql::Mssql;
        let (rename, presence) = check_no_cluster_roles(&dialect, &mut conn);
        assert_eq!(
            check_fields(&rename),
            (
                "rename_evidence",
                "SQL Server",
                "not_applicable",
                "SQL Server renames database roles through the typed plan; external cluster-role rename evidence does not apply",
            )
        );
        assert_eq!(
            check_fields(&presence),
            (
                "missing_roles",
                "SQL Server",
                "not_applicable",
                "SQL Server creates and renames database roles through the typed plan; the external cluster-role presence check does not apply",
            )
        );
        let named = RoleName::new("app");
        assert!(
            now(absent_cluster_roles(
                &dialect,
                &mut conn,
                &BTreeSet::from([named.clone()]),
            ))
            .expect("SQL Server has database roles")
            .is_empty()
        );
        refuse_missing_cluster_roles(&dialect, &[named]).expect("the typed plan creates it");
        assert!(
            now(external_role_renames(
                &dialect,
                &mut conn,
                &role_ids("old"),
                &role_ids("new"),
            ))
            .expect("the typed plan renames it")
            .renames
            .is_empty()
        );
    }

    #[test]
    fn sqlite_reports_no_cluster_role_step_for_an_empty_plan() {
        let (_tmp, mut conn) = TempDb::create();
        let dialect = pbps_sqlite::dialect::Sqlite::default();
        let (rename, presence) = check_no_cluster_roles(&dialect, &mut conn);
        assert_eq!(
            check_fields(&rename),
            (
                "rename_evidence",
                "SQLite",
                "not_applicable",
                "SQLite has no step for this check: no external cluster-role rename is declared",
            )
        );
        assert_eq!(
            check_fields(&presence),
            (
                "missing_roles",
                "SQLite",
                "not_applicable",
                "SQLite has no step for this check: no cluster role is incoming or renamed",
            )
        );
    }

    #[test]
    fn sqlite_refuses_both_named_and_missing_cluster_roles() {
        let (_tmp, mut conn) = TempDb::create();
        let dialect = pbps_sqlite::dialect::Sqlite::default();
        let role = RoleName::new("app");
        let absent = now(absent_cluster_roles(
            &dialect,
            &mut conn,
            &BTreeSet::from([role.clone()]),
        ))
        .expect_err("SQLite refuses a named cluster role");
        let missing = refuse_missing_cluster_roles(&dialect, &[role])
            .expect_err("SQLite refuses a missing cluster role");
        assert_eq!(absent.to_string(), "SQLite has no cluster roles");
        assert_eq!(missing.to_string(), "SQLite has no cluster roles");
    }

    #[test]
    fn sqlite_refuses_external_renames_and_incoming_cluster_roles() {
        let (_tmp, mut conn) = TempDb::create();
        let dialect = pbps_sqlite::dialect::Sqlite::default();
        let old = role_ids("old");
        let new = role_ids("new");
        let rename = now(external_role_renames(&dialect, &mut conn, &old, &new))
            .err()
            .expect("SQLite refuses a cluster-role rename");
        assert_eq!(
            rename.to_string(),
            "rename_evidence: SQLite has no step that confirms an external cluster-role rename"
        );
        let presence = reconcile_cluster_roles(
            &dialect,
            &old,
            &new,
            &BTreeMap::new(),
            &Schema::default(),
            &mut Schema::default(),
        )
        .expect_err("SQLite refuses an incoming cluster role");
        assert_eq!(
            presence.to_string(),
            "missing_roles: SQLite has no step that checks that a declared cluster role exists"
        );
    }

    #[test]
    fn postgres_prints_the_bootstrap_remedy_for_a_missing_cluster_role() {
        let error =
            refuse_missing_cluster_roles(&pbps_pg::Postgres::new(), &[RoleName::new("app")])
                .expect_err("PostgreSQL requires existing cluster roles at bootstrap");
        assert_eq!(
            error.to_string(),
            "postgres: role `app` is declared here and the cluster does not have it. A PostgreSQL \
             role is a cluster object, so pbps manages what a role is granted in this \
             database and not whether the role exists (ADR-0010 section 3). \
             Run it by hand, then plan again:\n\n    CREATE ROLE \"app\";"
        );
    }

    #[test]
    fn postgres_refuses_a_cluster_role_missing_from_the_queried_baseline() {
        let error = reconcile_cluster_roles(
            &pbps_pg::Postgres::new(),
            &IdsFile::default(),
            &role_ids("app"),
            &BTreeMap::new(),
            &Schema::default(),
            &mut Schema::default(),
        )
        .expect_err("the baseline must hold the cluster role");
        assert_eq!(
            error.to_string(),
            "missing_roles (PostgreSQL): declared cluster role `app` is missing; create or rename it first, then plan again"
        );
    }

    #[test]
    fn postgres_propagates_an_unreadable_cluster_for_presence_and_renames() {
        let (_tmp, mut conn) = TempDb::create();
        let dialect = pbps_pg::Postgres::new();
        let absent = now(absent_cluster_roles(
            &dialect,
            &mut conn,
            &BTreeSet::from([RoleName::new("app")]),
        ))
        .expect_err("PostgreSQL could not read role presence");
        let rename = now(external_role_renames(
            &dialect,
            &mut conn,
            &role_ids("old"),
            &role_ids("new"),
        ))
        .err()
        .expect("PostgreSQL could not read rename evidence");
        let expected = "a parameterized query returning rows is not available on a SQLite \
                        connection; SQLite is read through its own typed queries";
        assert_eq!(absent.to_string(), expected);
        assert_eq!(rename.to_string(), expected);
    }

    #[test]
    fn postgres_refuses_each_incomplete_rename_with_its_remedy() {
        let from = RoleName::new("old");
        let to = RoleName::new("new");
        for (evidence, expected) in [
            (
                RenameEvidence::BothPresent,
                "rename_evidence (PostgreSQL): postgres: both `old` and `new` exist in the \
                 cluster, so `new` is a different principal and not `old` under a new name. \
                 pbps does not own the principal (ADR-0010 section 3), and it cannot tell \
                 which of the two its declarations mean: renaming the role would move \
                 the grants, while granting to `new` would leave `old` holding everything \
                 it holds now. Resolve the name collision by hand, preserving the \
                 intended principal and its grants, then plan again.",
            ),
            (
                RenameEvidence::NeitherPresent,
                "rename_evidence (PostgreSQL): postgres: neither `old` nor `new` is in the \
                 cluster, so there is no principal to rename and none to grant on (ADR-0010 \
                 section 3). Restore the intended principal or correct the declarations, \
                 then plan again.",
            ),
            (
                RenameEvidence::NotRunYet,
                "rename_evidence (PostgreSQL): postgres: `old` is still in the cluster and `new` \
                 is not: the rename this revision declares has not been run. A PostgreSQL \
                 role is a cluster object and pbps does not own it (ADR-0010 section 3); \
                 the grants follow the role's oid, so nothing has to be re-granted afterwards. \
                 Run it by hand, then plan again:\n\n    ALTER ROLE \"old\" RENAME TO \"new\";",
            ),
        ] {
            let error = require_completed_rename(&from, &to, evidence)
                .expect_err("the recorded rename must be complete");
            assert_eq!(error.to_string(), expected);
        }
        require_completed_rename(&from, &to, RenameEvidence::Done).expect("the rename is complete");
    }
}
