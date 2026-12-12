//! Connected checks for permission and row-security support (DEC-2798.27).

use std::collections::{BTreeMap, BTreeSet};

use pbps_cli::resolver::server::PlanningDialect;
use pbps_db::Conn;
use pbps_model::{Change, ChangeSet, IdsFile, RoleName, TableName};

use super::Features;
use crate::engine::ConnectedCheck;
use crate::engine::apply_session::sqlite::{has_change, refuse_if};
use crate::engine::plan_session::defaults::not_applicable;

/// Whether engine `E` checks permission support against the connected server.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) const fn is_present<E: Features>() -> bool {
    <E::PermissionSupport as Feature<E>>::PRESENT
}

/// Connected checks of what permissions and policies the server can carry.
#[allow(async_fn_in_trait)]
pub(crate) trait Feature<E: crate::emission::Engine + PlanningDialect> {
    const PRESENT: bool;

    /// Refuses a plan the server's version or the deployer's ownership cannot
    /// carry (a permission the server lacks, a row-security table the deployer
    /// does not own), before the first statement. Asked alone by bootstrap and
    /// beside the generation support by a saved plan's connection.
    ///
    /// Required: an engine that was never asked must not read as one that has
    /// nothing to refuse.
    async fn permission_support(
        dialect: &E,
        conn: &mut Conn,
        changes: &ChangeSet,
        ids: &IdsFile,
    ) -> anyhow::Result<ConnectedCheck>;
}

/// Checks permissions at the caller's current position and returns the planning row.
pub(crate) async fn check<E: Features>(
    dialect: &E,
    conn: &mut Conn,
    changes: &ChangeSet,
    ids: &IdsFile,
) -> anyhow::Result<ConnectedCheck> {
    E::PermissionSupport::permission_support(dialect, conn, changes, ids).await
}

/// The default for engines without a connected permission check.
#[allow(dead_code, reason = "available for engines that use the shared answer")]
pub(crate) struct Absent;

impl<E: crate::emission::Engine + PlanningDialect> Feature<E> for Absent {
    const PRESENT: bool = false;

    async fn permission_support(
        dialect: &E,
        _conn: &mut Conn,
        changes: &ChangeSet,
        ids: &IdsFile,
    ) -> anyhow::Result<ConnectedCheck> {
        check_absent(dialect.name(), changes, ids)
    }
}

/// The permission check selects grants, policies and standing policy owners.
#[cfg_attr(
    not(test),
    allow(dead_code, reason = "no shipped engine names `Absent` here")
)]
pub(in crate::engine) fn check_absent(
    engine: &'static str,
    changes: &ChangeSet,
    ids: &IdsFile,
) -> anyhow::Result<ConnectedCheck> {
    anyhow::ensure!(
        !changes.changes.iter().any(|p| matches!(
            p.change,
            pbps_model::Change::Permission(pbps_model::GrantChange::Grant { .. })
                | pbps_model::Change::Policy(_)
        )) && crate::row_security::standing_owners(changes, ids)?.is_empty(),
        "{engine} has no step that checks the permissions a plan grants or the policies it writes"
    );
    Ok(not_applicable(
        engine,
        "permission_support",
        "the plan grants nothing and writes no policy",
    ))
}

/// SQL Server validates permissions in its dialect.
pub(crate) struct Mssql;

impl Feature<pbps_mssql::Mssql> for Mssql {
    const PRESENT: bool = false;

    async fn permission_support(
        _dialect: &pbps_mssql::Mssql,
        _conn: &mut Conn,
        _changes: &ChangeSet,
        _ids: &IdsFile,
    ) -> anyhow::Result<ConnectedCheck> {
        Ok(ConnectedCheck {
            name: "permission_support",
            engine: "SQL Server",
            status: "not_applicable",
            message: "SQL Server permissions are validated by its dialect; the PostgreSQL \
                      permission-version check does not apply"
                .to_owned(),
        })
    }
}

/// SQLite refuses permission and row-security changes.
pub(crate) struct Sqlite;

impl Feature<pbps_sqlite::dialect::Sqlite> for Sqlite {
    const PRESENT: bool = false;

    /// Does not exist on this engine: SQLite has no permissions, grants or
    /// row-security policies; refuses if a plan carries any.
    async fn permission_support(
        _dialect: &pbps_sqlite::dialect::Sqlite,
        _conn: &mut Conn,
        changes: &ChangeSet,
        ids: &IdsFile,
    ) -> anyhow::Result<ConnectedCheck> {
        let has_perm = has_change(changes, |c| {
            matches!(c, Change::Permission(_) | Change::Policy(_))
        });
        refuse_if(
            has_perm || !crate::row_security::standing_owners(changes, ids)?.is_empty(),
            "SQLite has no permissions, grants or row-security policies",
        )?;
        Ok(not_applicable(
            "SQLite",
            "permission_support",
            "SQLite has no permissions, grants or row-security policies",
        ))
    }
}

/// PostgreSQL reads row-security ownership, recipients and server version.
pub(crate) struct Postgres;

impl Feature<pbps_pg::Postgres> for Postgres {
    const PRESENT: bool = true;

    async fn permission_support(
        _dialect: &pbps_pg::Postgres,
        conn: &mut Conn,
        changes: &ChangeSet,
        ids: &IdsFile,
    ) -> anyhow::Result<ConnectedCheck> {
        let tables = crate::row_security::standing_owners(changes, ids)?;
        let ownership = pbps_pg::ownership::table_ownership(conn, &tables)
            .await
            .map_err(|error| {
                anyhow::Error::new(error).context(format!(
                    "cannot read effective ownership for row-security tables: {}",
                    tables
                        .iter()
                        .map(|table| table.shown().to_string())
                        .collect::<Vec<_>>()
                        .join(", ")
                ))
            })?;
        refuse_policy_owner_problems(ownership)?;
        refuse_missing_policy_roles(conn, changes).await?;
        let version = pbps_pg::roles::server_version_num(conn).await?;
        check_granted_permissions(version, changes)
    }
}

fn refuse_policy_owner_problems(ownership: Vec<(TableName, bool, bool)>) -> anyhow::Result<()> {
    for (table, present, owned) in ownership {
        if !present {
            anyhow::bail!(
                "{}: standing row-security table is absent; plan again",
                table.shown()
            );
        }
        if !owned {
            anyhow::bail!(
                "{}: the deployer must own the table to change row-security policies or flags",
                table.shown()
            );
        }
    }
    Ok(())
}

/// Check the permissions this deployment will grant, not every permission in
/// its recorded snapshot. A removal must not be refused for a grant it no
/// longer issues. The server version is checked again on apply because a
/// saved plan can travel between environments (DECISIONS 429).
fn check_granted_permissions(version: i64, changes: &ChangeSet) -> anyhow::Result<ConnectedCheck> {
    let mut roles: BTreeMap<pbps_model::RoleName, pbps_model::Role> = BTreeMap::new();
    for planned in &changes.changes {
        if let pbps_model::Change::Permission(pbps_model::GrantChange::Grant {
            role,
            target,
            permissions,
        }) = &planned.change
        {
            roles
                .entry(role.clone())
                .or_default()
                .grants
                .entry(target.clone())
                .or_default()
                .extend(permissions.iter().copied());
        }
    }
    let errors: Vec<String> = roles
        .iter()
        .flat_map(|(name, role)| pbps_pg::roles::unsupported_permissions(version, name, role))
        .map(|error| error.to_string())
        .collect();
    if !errors.is_empty() {
        anyhow::bail!("permission_support (PostgreSQL): {}", errors.join("\n"));
    }
    Ok(ConnectedCheck {
        name: "permission_support",
        engine: "PostgreSQL",
        status: "passed",
        message: format!(
            "PostgreSQL server_version_num {version} supports the permissions \
                          this plan grants"
        ),
    })
}

type PolicyRecipient<'a> = (&'a TableName, &'a str, &'a BTreeSet<RoleName>);

/// Policy recipients need not be declared roles: an existing cluster role may
/// receive a policy without any managed grants. Ask the connected role reader,
/// shared by plan, bootstrap and saved-plan apply, rather than the managed scope.
async fn refuse_missing_policy_roles(conn: &mut Conn, changes: &ChangeSet) -> anyhow::Result<()> {
    let policies: Vec<PolicyRecipient<'_>> = changes
        .changes
        .iter()
        .filter_map(|step| {
            if let pbps_model::Change::Policy(pbps_model::PolicyChange::CreatePolicy {
                table,
                name,
                policy,
                ..
            }) = &step.change
                && let pbps_model::PolicyRoles::Roles(roles) = &policy.to
            {
                Some((table, name.as_str(), roles))
            } else {
                // PUBLIC is a target in its own right, never a role to look up.
                None
            }
        })
        .collect();
    let recipients = policies
        .iter()
        .flat_map(|(_, _, roles)| roles.iter())
        .collect();
    let missing: BTreeSet<_> = pbps_pg::roles::missing_roles(conn, &recipients)
        .await?
        .into_iter()
        .collect();
    refuse_missing_policy_recipients(&policies, &missing)
}

fn refuse_missing_policy_recipients(
    policies: &[PolicyRecipient<'_>],
    missing: &BTreeSet<RoleName>,
) -> anyhow::Result<()> {
    let problems: Vec<_> = policies
        .iter()
        .flat_map(|(table, policy, roles)| {
            roles.iter().filter(|role| missing.contains(*role)).map(|role| {
                format!(
                    "policy `{}` on {} names missing cluster role `{}`; create it first, then plan again",
                    pbps_model::escape::Escaped(policy),
                    table.shown(),
                    role.shown()
                )
            })
        })
        .collect();
    if !problems.is_empty() {
        anyhow::bail!("missing_roles (PostgreSQL): {}", problems.join("\n"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::plan_session::sqlite::test_support::{TempDb, now};
    use pbps_model::{
        GrantChange, GrantTarget, Permission, PlannedChange, PolicyChange, PolicyRoles, RowPolicy,
        RowSecurityOrigin, Uid, UidKind,
    };

    const NO_SQLITE_QUERY: &str = "a query returning rows is not available on a SQLite \
                                  connection; SQLite is read through its own typed queries";
    const NO_SQLITE_PARAMETERIZED_QUERY: &str = "a parameterized query returning rows is not available on a SQLite connection; \
         SQLite is read through its own typed queries";

    fn plan(change: Change) -> ChangeSet {
        ChangeSet {
            changes: vec![PlannedChange::new(change)],
        }
    }

    fn table() -> TableName {
        TableName::new("app", "t")
    }

    fn grant(permission: Permission) -> ChangeSet {
        plan(Change::Permission(GrantChange::Grant {
            role: RoleName::new("app"),
            target: GrantTarget::Object(table()),
            permissions: BTreeSet::from([permission]),
        }))
    }

    fn policy(to: PolicyRoles) -> ChangeSet {
        plan(Change::Policy(PolicyChange::CreatePolicy {
            table: table(),
            name: "read".into(),
            policy: RowPolicy {
                to,
                ..RowPolicy::default()
            },
            origin: RowSecurityOrigin::Standing,
        }))
    }

    #[test]
    fn only_postgres_has_a_connected_permission_support_check() {
        assert!(is_present::<pbps_pg::Postgres>());
        assert!(!is_present::<pbps_mssql::Mssql>());
        assert!(!is_present::<pbps_sqlite::dialect::Sqlite>());
    }

    #[test]
    fn absent_reports_no_step_when_the_plan_grants_nothing_and_writes_no_policy() {
        let row = check_absent("thirdsql", &ChangeSet::default(), &IdsFile::default())
            .expect("an empty plan needs no permission check");
        assert_eq!(row.name, "permission_support");
        assert_eq!(row.engine, "thirdsql");
        assert_eq!(row.status, "not_applicable");
        assert_eq!(
            row.message,
            "thirdsql has no step for this check: the plan grants nothing and writes no policy"
        );
    }

    #[test]
    fn absent_refuses_a_grant_or_policy_naming_the_engine() {
        for changes in [grant(Permission::Select), policy(PolicyRoles::Public)] {
            let error = check_absent("thirdsql", &changes, &IdsFile::default())
                .expect_err("a permission check is required");
            assert_eq!(
                error.to_string(),
                "thirdsql has no step that checks the permissions a plan grants or the policies it writes"
            );
        }
    }

    #[test]
    fn sql_server_reports_that_its_dialect_validates_permissions() {
        let (_tmp, mut conn) = TempDb::create();
        for changes in [ChangeSet::default(), grant(Permission::Select)] {
            let row = now(check(
                &pbps_mssql::Mssql,
                &mut conn,
                &changes,
                &IdsFile::default(),
            ))
            .expect("SQL Server requires no connected check");
            assert_eq!(row.name, "permission_support");
            assert_eq!(row.engine, "SQL Server");
            assert_eq!(row.status, "not_applicable");
            assert_eq!(
                row.message,
                "SQL Server permissions are validated by its dialect; the PostgreSQL \
                 permission-version check does not apply"
            );
        }
    }

    #[test]
    fn sqlite_reports_no_permission_step_for_an_empty_plan() {
        let (_tmp, mut conn) = TempDb::create();
        let row = now(check(
            &pbps_sqlite::dialect::Sqlite::default(),
            &mut conn,
            &ChangeSet::default(),
            &IdsFile::default(),
        ))
        .expect("SQLite needs no permission check for an empty plan");
        assert_eq!(row.name, "permission_support");
        assert_eq!(row.engine, "SQLite");
        assert_eq!(row.status, "not_applicable");
        assert_eq!(
            row.message,
            "SQLite has no step for this check: SQLite has no permissions, grants or row-security policies"
        );
    }

    #[test]
    fn sqlite_refuses_grants_revokes_and_policies_with_the_same_message() {
        let (_tmp, mut conn) = TempDb::create();
        let dialect = pbps_sqlite::dialect::Sqlite::default();
        let revoke = plan(Change::Permission(GrantChange::Revoke {
            role: RoleName::new("app"),
            target: GrantTarget::Object(table()),
            permissions: BTreeSet::from([Permission::Select]),
        }));
        for changes in [
            grant(Permission::Select),
            revoke,
            policy(PolicyRoles::Public),
        ] {
            let error = now(check(&dialect, &mut conn, &changes, &IdsFile::default()))
                .expect_err("SQLite has no permissions or policies");
            assert_eq!(
                error.to_string(),
                "SQLite has no permissions, grants or row-security policies"
            );
        }
    }

    #[test]
    fn postgres_checks_the_server_version_even_for_an_empty_plan() {
        let (_tmp, mut conn) = TempDb::create();
        let changes = ChangeSet::default();
        let row = check_granted_permissions(160_015, &changes).expect("nothing to grant");
        assert_eq!(row.name, "permission_support");
        assert_eq!(row.engine, "PostgreSQL");
        assert_eq!(row.status, "passed");
        assert_eq!(
            row.message,
            "PostgreSQL server_version_num 160015 supports the permissions this plan grants"
        );
        let error = now(check(
            &pbps_pg::Postgres::new(),
            &mut conn,
            &changes,
            &IdsFile::default(),
        ))
        .expect_err("PostgreSQL still asks for the version");
        assert_eq!(error.to_string(), NO_SQLITE_QUERY);
    }

    #[test]
    fn postgres_refuses_an_untracked_or_unreadable_standing_policy_owner() {
        let (_tmp, mut conn) = TempDb::create();
        let dialect = pbps_pg::Postgres::new();
        let changes = policy(PolicyRoles::Public);
        let mut ids = IdsFile::default();
        let untracked = now(check(&dialect, &mut conn, &changes, &ids))
            .expect_err("the policy needs a tracked owner");
        assert_eq!(
            untracked.to_string(),
            "app.t: row-security operation has no tracked table owner"
        );
        ids.tables
            .insert(Uid::derived(UidKind::Table, "app.t", 0), table());
        let unreadable = now(check(&dialect, &mut conn, &changes, &ids))
            .expect_err("the standing owner must be read");
        assert_eq!(
            format!("{unreadable:#}"),
            format!(
                "cannot read effective ownership for row-security tables: app.t: \
                 {NO_SQLITE_PARAMETERIZED_QUERY}"
            )
        );
    }

    #[test]
    fn postgres_distinguishes_an_absent_policy_table_from_one_the_deployer_does_not_own() {
        let absent = refuse_policy_owner_problems(vec![(table(), false, false)])
            .expect_err("the standing table must exist");
        assert_eq!(
            absent.to_string(),
            "app.t: standing row-security table is absent; plan again"
        );
        let unowned = refuse_policy_owner_problems(vec![(table(), true, false)])
            .expect_err("the deployer must own the standing table");
        assert_eq!(
            unowned.to_string(),
            "app.t: the deployer must own the table to change row-security policies or flags"
        );
        refuse_policy_owner_problems(vec![(table(), true, true)]).expect("the deployer owns it");
    }

    #[test]
    fn postgres_checks_named_policy_recipients_and_accepts_public_without_a_role_read() {
        let (_tmp, mut conn) = TempDb::create();
        now(refuse_missing_policy_roles(
            &mut conn,
            &policy(PolicyRoles::Public),
        ))
        .expect("PUBLIC requires no catalog role");
        let roles = BTreeSet::from([RoleName::new("reader")]);
        let unreadable = now(refuse_missing_policy_roles(
            &mut conn,
            &policy(PolicyRoles::Roles(roles.clone())),
        ))
        .expect_err("a named policy recipient must be read");
        assert_eq!(unreadable.to_string(), NO_SQLITE_PARAMETERIZED_QUERY);
        let table = table();
        let error = refuse_missing_policy_recipients(&[(&table, "read", &roles)], &roles)
            .expect_err("PostgreSQL requires the named role to exist");
        assert_eq!(
            error.to_string(),
            "missing_roles (PostgreSQL): policy `read` on app.t names missing cluster role `reader`; \
             create it first, then plan again"
        );
    }

    #[test]
    fn postgres_refuses_maintain_before_version_seventeen() {
        let changes = grant(Permission::Maintain);
        let error = check_granted_permissions(160_015, &changes).expect_err("MAINTAIN needs 17");
        assert_eq!(
            error.to_string(),
            "permission_support (PostgreSQL): postgres: role `app`: `maintain` on `app.t` needs \
             PostgreSQL 17 or later, and this server is 16.15; on an older one the engine answers \
             `unrecognized privilege type \"maintain\"` -- measured on 16.15 -- which is a \
             statement that would fail after everything ordered before it had run. Remove it, or \
             upgrade the server"
        );
        check_granted_permissions(170_000, &changes).expect("17 supports MAINTAIN");
    }
}
