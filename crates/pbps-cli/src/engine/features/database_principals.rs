//! Connected checks for database principals (DEC-2798.26).

use std::collections::BTreeMap;

use anyhow::Context as _;
use pbps_cli::resolver::server::PlanningDialect;
use pbps_db::Conn;
use pbps_dialect::Dialect as _;
use pbps_model::{ChangeSet, RoleName};

use super::Features;
use crate::dependents::schedule::RoleMembers;
use crate::engine::plan_session::sqlite::sqlite_has_no_roles;

/// The securables each role owns.
pub(crate) type RoleOwnership = BTreeMap<RoleName, Vec<String>>;

/// Whether engine `E` reads facts about principals managed by the plan.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) const fn is_present<E: Features>() -> bool {
    <E::DatabasePrincipals as Feature<E>>::PRESENT
}

/// Connected facts about the roles a typed plan creates, renames or drops.
#[allow(async_fn_in_trait)]
pub(crate) trait Feature<E: crate::emission::Engine + PlanningDialect> {
    const PRESENT: bool;

    /// The members and the owned securables of every user-defined role, for the
    /// `DROP ROLE` that has to remove them first and that the engine will not
    /// run over an owner (ADR-0005). Required: an engine whose roles are not
    /// this tool's to drop refuses by name, and an empty answer from one never
    /// asked would read as "no member, owns nothing".
    async fn role_drop_facts(conn: &mut Conn) -> anyhow::Result<(RoleMembers, RoleOwnership)>;

    /// Among `names`, the pairs the database reads as one name (DECISIONS 123).
    /// Required, for the reason of [`Self::role_drop_facts`].
    async fn alike_role_names(
        conn: &mut Conn,
        names: &[&str],
    ) -> anyhow::Result<Vec<(String, String)>>;

    /// The database principals holding any of `names`, except the ones this plan
    /// vacates (DECISIONS 118, 119). Required, for the reason of
    /// [`Self::role_drop_facts`].
    async fn principal_name_holders(
        conn: &mut Conn,
        names: &[&str],
        vacated: &[&str],
    ) -> anyhow::Result<Vec<(String, String, String)>>;

    /// Every securable each user-defined role owns, which the engine will not
    /// drop the role over. Required: an engine whose roles are not this tool's
    /// to drop refuses by name, and an empty answer from one never asked would
    /// read as "owns nothing".
    async fn role_owned_securables(conn: &mut Conn) -> anyhow::Result<RoleOwnership>;

    /// Reads the members that the schedule writes into a role drop.
    async fn read_drop_members(dialect: &E, conn: &mut Conn) -> anyhow::Result<RoleMembers>;
}

/// Dispatches [`Feature::role_drop_facts`] from a concrete `dialect` value.
pub(crate) async fn role_drop_facts<E: Features>(
    _dialect: &E,
    conn: &mut Conn,
) -> anyhow::Result<(RoleMembers, RoleOwnership)> {
    <E::DatabasePrincipals as Feature<E>>::role_drop_facts(conn).await
}

/// Dispatches [`Feature::alike_role_names`] from a concrete `dialect` value.
pub(crate) async fn alike_role_names<E: Features>(
    _dialect: &E,
    conn: &mut Conn,
    names: &[&str],
) -> anyhow::Result<Vec<(String, String)>> {
    <E::DatabasePrincipals as Feature<E>>::alike_role_names(conn, names).await
}

/// Dispatches [`Feature::principal_name_holders`] from a concrete `dialect` value.
pub(crate) async fn principal_name_holders<E: Features>(
    _dialect: &E,
    conn: &mut Conn,
    names: &[&str],
    vacated: &[&str],
) -> anyhow::Result<Vec<(String, String, String)>> {
    <E::DatabasePrincipals as Feature<E>>::principal_name_holders(conn, names, vacated).await
}

/// Dispatches [`Feature::role_owned_securables`] from a concrete `dialect` value.
pub(crate) async fn role_owned_securables<E: Features>(
    _dialect: &E,
    conn: &mut Conn,
) -> anyhow::Result<RoleOwnership> {
    <E::DatabasePrincipals as Feature<E>>::role_owned_securables(conn).await
}

/// Reads role memberships before the schedule when the plan drops a role.
pub(crate) async fn role_members_before_schedule<E: Features>(
    dialect: &E,
    conn: &mut Conn,
    changes: &ChangeSet,
) -> anyhow::Result<Option<RoleMembers>> {
    if drops_a_role(changes) {
        <E::DatabasePrincipals as Feature<E>>::read_drop_members(dialect, conn)
            .await
            .map(Some)
    } else {
        Ok(None)
    }
}

/// Whether the plan drops a role, whose members the schedule writes in.
fn drops_a_role(changes: &ChangeSet) -> bool {
    changes.changes.iter().any(|p| {
        matches!(
            p.change,
            pbps_model::Change::Role(pbps_model::RoleChange::DropRole { .. })
        )
    })
}

/// SQL Server reads the catalog for roles the plan manages.
pub(crate) struct Mssql;

impl Feature<pbps_mssql::Mssql> for Mssql {
    const PRESENT: bool = true;

    async fn role_drop_facts(conn: &mut Conn) -> anyhow::Result<(RoleMembers, RoleOwnership)> {
        let members = role_members(conn)
            .await
            .context("cannot read the role memberships")?;
        let owned = pbps_mssql::catalog::role_owned_securables(conn)
            .await
            .context("cannot read what the roles own")?;
        Ok((members, owned))
    }

    async fn alike_role_names(
        conn: &mut Conn,
        names: &[&str],
    ) -> anyhow::Result<Vec<(String, String)>> {
        Ok(pbps_mssql::catalog::names_alike(conn, names).await?)
    }

    async fn principal_name_holders(
        conn: &mut Conn,
        names: &[&str],
        vacated: &[&str],
    ) -> anyhow::Result<Vec<(String, String, String)>> {
        Ok(pbps_mssql::catalog::principals_holding(conn, names, vacated).await?)
    }

    async fn role_owned_securables(conn: &mut Conn) -> anyhow::Result<RoleOwnership> {
        Ok(pbps_mssql::catalog::role_owned_securables(conn).await?)
    }

    async fn read_drop_members(
        _dialect: &pbps_mssql::Mssql,
        conn: &mut Conn,
    ) -> anyhow::Result<RoleMembers> {
        // A role this plan drops still has this environment's members, which
        // the engine will not drop it over. They are read here, for the
        // schedule to write into the plan by name, so the artifact the gate
        // approves lists exactly who is removed (ADR-0005) — never found
        // again at apply time, where nobody would have reviewed them.
        role_members(conn)
            .await
            .map_err(|e| e.context("cannot read the role memberships"))
    }
}

/// PostgreSQL refuses questions about roles a plan would manage.
pub(crate) struct Postgres;

impl Feature<pbps_pg::Postgres> for Postgres {
    const PRESENT: bool = false;

    async fn role_drop_facts(_conn: &mut Conn) -> anyhow::Result<(RoleMembers, RoleOwnership)> {
        // A PostgreSQL role is the cluster's, so a plan for it drops none.
        Err(roles_are_the_clusters("reading the role memberships"))
            .context("cannot read the role memberships")
    }

    async fn alike_role_names(
        _conn: &mut Conn,
        _names: &[&str],
    ) -> anyhow::Result<Vec<(String, String)>> {
        Err(roles_are_the_clusters("comparing the declared role names"))
    }

    async fn principal_name_holders(
        _conn: &mut Conn,
        _names: &[&str],
        _vacated: &[&str],
    ) -> anyhow::Result<Vec<(String, String, String)>> {
        Err(roles_are_the_clusters(
            "reading which principals hold a name",
        ))
    }

    async fn role_owned_securables(_conn: &mut Conn) -> anyhow::Result<RoleOwnership> {
        // A PostgreSQL role is the cluster's, so a plan for it drops none.
        Err(roles_are_the_clusters("reading what the roles own"))
    }

    async fn read_drop_members(
        _dialect: &pbps_pg::Postgres,
        _conn: &mut Conn,
    ) -> anyhow::Result<RoleMembers> {
        // PostgreSQL plans no role drop because the roles belong to the cluster.
        Err(roles_are_the_clusters("reading the role memberships")
            .context("cannot read the role memberships"))
    }
}

/// SQLite refuses questions about roles.
pub(crate) struct Sqlite;

impl Feature<pbps_sqlite::dialect::Sqlite> for Sqlite {
    const PRESENT: bool = false;

    /// Does not exist on this engine: SQLite has no roles; refused rather than
    /// answered empty because callers ask this only for a plan that drops a role.
    async fn role_drop_facts(_conn: &mut Conn) -> anyhow::Result<(RoleMembers, RoleOwnership)> {
        Err(sqlite_has_no_roles(
            "reading role memberships and owned securables",
        ))
    }

    /// Does not exist on this engine: SQLite has no roles; refused rather than
    /// answered empty because callers ask this only for a plan creating or
    /// renaming roles.
    async fn alike_role_names(
        _conn: &mut Conn,
        _names: &[&str],
    ) -> anyhow::Result<Vec<(String, String)>> {
        Err(sqlite_has_no_roles("comparing declared role names"))
    }

    /// Does not exist on this engine: SQLite has no roles; refused rather than
    /// answered empty because callers ask this only for a plan creating or
    /// renaming roles.
    async fn principal_name_holders(
        _conn: &mut Conn,
        _names: &[&str],
        _vacated: &[&str],
    ) -> anyhow::Result<Vec<(String, String, String)>> {
        Err(sqlite_has_no_roles("reading which principals hold a name"))
    }

    /// SQLite has no roles; a plan that asks what a dropped role owns was not
    /// built for SQLite (refused rather than answered empty).
    async fn role_owned_securables(_conn: &mut Conn) -> anyhow::Result<RoleOwnership> {
        Err(sqlite_has_no_roles("reading what the roles own"))
    }

    async fn read_drop_members(
        dialect: &pbps_sqlite::dialect::Sqlite,
        _conn: &mut Conn,
    ) -> anyhow::Result<RoleMembers> {
        let engine = dialect.name();
        anyhow::bail!("{engine} has no step that reads the members of a role this plan drops")
    }
}

async fn role_members(conn: &mut Conn) -> anyhow::Result<RoleMembers> {
    Ok(pbps_mssql::catalog::role_members(conn).await?)
}

/// Why the database role questions refuse on PostgreSQL.
///
/// A PostgreSQL role is the cluster's, so that dialect answers `false` to
/// `manages_roles` and the differ builds no `CreateRole`, `RenameRole` or
/// `DropRole` for it (DECISIONS 211). Each of these questions exists to clear
/// one of those three statements before it runs, so on that engine there is
/// never a plan to ask them for — and an arm that answered "none" would be an
/// empty answer to a question that was never asked, which is the shape this
/// tool refuses everywhere else.
fn roles_are_the_clusters(question: &str) -> anyhow::Error {
    anyhow::anyhow!(
        "{question} is a question about a role this tool creates, renames or drops, and a \
         PostgreSQL role is the cluster's: this dialect plans none of those statements \
         (DECISIONS 211), so a plan that asks this was not built for this engine"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::plan_session::sqlite::test_support::{TempDb, now};
    use pbps_model::{Change, PlannedChange, RoleChange, Uid, UidKind};

    fn role_drop() -> ChangeSet {
        ChangeSet {
            changes: vec![PlannedChange::new(Change::Role(RoleChange::DropRole {
                uid: Uid::derived(UidKind::Role, "app", 0),
                name: RoleName::new("app"),
                members: Vec::new(),
            }))],
        }
    }

    #[test]
    fn only_sql_server_reads_database_principal_facts() {
        assert!(is_present::<pbps_mssql::Mssql>());
        assert!(!is_present::<pbps_pg::Postgres>());
        assert!(!is_present::<pbps_sqlite::dialect::Sqlite>());
    }

    #[test]
    fn a_plan_without_a_role_drop_needs_no_membership_read() {
        let (_tmp, mut conn) = TempDb::create();
        let changes = ChangeSet::default();
        let mssql = now(role_members_before_schedule(
            &pbps_mssql::Mssql,
            &mut conn,
            &changes,
        ))
        .expect("SQL Server has no role drop to read for");
        let postgres = now(role_members_before_schedule(
            &pbps_pg::Postgres::new(),
            &mut conn,
            &changes,
        ))
        .expect("PostgreSQL has no role drop to refuse");
        let sqlite = now(role_members_before_schedule(
            &pbps_sqlite::dialect::Sqlite::default(),
            &mut conn,
            &changes,
        ))
        .expect("SQLite has no role drop to refuse");
        assert!(mssql.is_none());
        assert!(postgres.is_none());
        assert!(sqlite.is_none());
    }

    #[test]
    fn sql_server_has_no_name_facts_to_read_for_an_empty_request() {
        let (_tmp, mut conn) = TempDb::create();
        let dialect = pbps_mssql::Mssql;
        assert!(
            now(alike_role_names(&dialect, &mut conn, &[]))
                .expect("no names to compare")
                .is_empty()
        );
        assert!(
            now(principal_name_holders(&dialect, &mut conn, &[], &[]))
                .expect("no names to look up")
                .is_empty()
        );
    }

    #[test]
    fn sql_server_propagates_catalog_read_failures() {
        let (_tmp, mut conn) = TempDb::create();
        let dialect = pbps_mssql::Mssql;
        let query_failure = "a query returning rows is not available on a SQLite connection; \
                             SQLite is read through its own typed queries";
        let members_failure = format!("cannot read the role memberships: {query_failure}");
        let drop = now(role_drop_facts(&dialect, &mut conn))
            .expect_err("SQL Server apply requires the membership read");
        let schedule = now(role_members_before_schedule(
            &dialect,
            &mut conn,
            &role_drop(),
        ))
        .expect_err("SQL Server planning requires the membership read");
        assert_eq!(format!("{drop:#}"), members_failure);
        assert_eq!(format!("{schedule:#}"), members_failure);
        let alike = now(alike_role_names(&dialect, &mut conn, &["a", "A"]))
            .expect_err("SQL Server must compare both role names");
        let holders = now(principal_name_holders(&dialect, &mut conn, &["a"], &[]))
            .expect_err("SQL Server must check the principal name");
        let owned = now(role_owned_securables(&dialect, &mut conn))
            .expect_err("SQL Server must read role ownership");
        for error in [alike, holders, owned] {
            assert_eq!(error.to_string(), query_failure);
        }
    }

    #[test]
    fn postgres_refuses_questions_about_roles_the_plan_would_manage() {
        let (_tmp, mut conn) = TempDb::create();
        let dialect = pbps_pg::Postgres::new();
        let reason = "is a question about a role this tool creates, renames or drops, and a \
                      PostgreSQL role is the cluster's: this dialect plans none of those statements \
                      (DECISIONS 211), so a plan that asks this was not built for this engine";
        let drop = now(role_drop_facts(&dialect, &mut conn))
            .expect_err("PostgreSQL refuses database-role drop facts");
        let schedule = now(role_members_before_schedule(
            &dialect,
            &mut conn,
            &role_drop(),
        ))
        .expect_err("PostgreSQL refuses to schedule a database-role drop");
        let members =
            format!("cannot read the role memberships: reading the role memberships {reason}");
        assert_eq!(format!("{drop:#}"), members);
        assert_eq!(format!("{schedule:#}"), members);
        let alike = now(alike_role_names(&dialect, &mut conn, &["a", "A"]))
            .expect_err("PostgreSQL refuses database-role name comparisons");
        let holders = now(principal_name_holders(&dialect, &mut conn, &["a"], &[]))
            .expect_err("PostgreSQL refuses database-role name holders");
        let owned = now(role_owned_securables(&dialect, &mut conn))
            .expect_err("PostgreSQL refuses database-role ownership facts");
        for (question, error) in [
            ("comparing the declared role names", alike),
            ("reading which principals hold a name", holders),
            ("reading what the roles own", owned),
        ] {
            assert_eq!(error.to_string(), format!("{question} {reason}"));
        }
    }

    #[test]
    fn sqlite_refuses_role_questions_naming_the_engine() {
        let (_tmp, mut conn) = TempDb::create();
        let dialect = pbps_sqlite::dialect::Sqlite::default();
        let reason = "is a question about a role this tool creates, renames or drops, and SQLite \
                      has no roles: this dialect plans none of those statements, so a plan that asks this was \
                      not built for SQLite";
        let drop =
            now(role_drop_facts(&dialect, &mut conn)).expect_err("SQLite refuses role-drop facts");
        let alike = now(alike_role_names(&dialect, &mut conn, &["a", "A"]))
            .expect_err("SQLite refuses role-name comparisons");
        let holders = now(principal_name_holders(&dialect, &mut conn, &["a"], &[]))
            .expect_err("SQLite refuses principal-name holders");
        let owned = now(role_owned_securables(&dialect, &mut conn))
            .expect_err("SQLite refuses role ownership facts");
        for (question, error) in [
            ("reading role memberships and owned securables", drop),
            ("comparing declared role names", alike),
            ("reading which principals hold a name", holders),
            ("reading what the roles own", owned),
        ] {
            assert_eq!(error.to_string(), format!("{question} {reason}"));
        }
        let schedule = now(role_members_before_schedule(
            &dialect,
            &mut conn,
            &role_drop(),
        ))
        .expect_err("SQLite refuses to schedule a role drop");
        assert_eq!(
            schedule.to_string(),
            "sqlite has no step that reads the members of a role this plan drops"
        );
    }
}
