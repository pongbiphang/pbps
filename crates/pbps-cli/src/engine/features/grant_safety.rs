//! Grant checks against scoped ownership and grantor evidence (DEC-2798.28).

use std::collections::BTreeMap;

use pbps_cli::resolver::server::PlanningDialect;
use pbps_db::catalog::Unrevocable;
use pbps_model::{Change, ChangeSet, GrantTarget, IdsFile, RoleName, SavedPlan};

use super::Features;
use crate::engine::ConnectedCheck;
use crate::engine::apply_session::sqlite::{has_change, refuse_if};
use crate::engine::plan_session::defaults::not_applicable;

/// Whether engine `E` checks grants against ownership and grantor evidence.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) const fn is_present<E: Features>() -> bool {
    <E::GrantSafety as Feature<E>>::PRESENT
}

/// Checks grants to owners and whether revokes can remove the recorded grants.
pub(crate) trait Feature<E: crate::emission::Engine + PlanningDialect> {
    const PRESENT: bool;

    /// Refuses a grant on what the connected role will own (#261), which the
    /// engine writes only as the owner's default entry. Apart from
    /// [`Self::unrevocable_grants`] because bootstrap asks only this one: it
    /// revokes nothing. Required, for the reason of
    /// [`permission_support`](super::permission_support::check).
    fn owned_targets(
        dialect: &E,
        changes: &ChangeSet,
        ids: &IdsFile,
        owners: &BTreeMap<GrantTarget, RoleName>,
        session_role: &RoleName,
    ) -> anyhow::Result<ConnectedCheck>;

    /// Refuses a plan that revokes a grant no `REVOKE` from this connection
    /// could take away (#251). Required, for the reason of
    /// [`permission_support`](super::permission_support::check).
    fn unrevocable_grants(
        dialect: &E,
        changes: &ChangeSet,
        ids: &IdsFile,
        unrevocable: &[Unrevocable],
    ) -> anyhow::Result<ConnectedCheck>;
}

/// Dispatches [`Feature::owned_targets`] from a concrete `dialect` value.
pub(crate) fn owned_targets<E: Features>(
    dialect: &E,
    changes: &ChangeSet,
    ids: &IdsFile,
    owners: &BTreeMap<GrantTarget, RoleName>,
    session_role: &RoleName,
) -> anyhow::Result<ConnectedCheck> {
    E::GrantSafety::owned_targets(dialect, changes, ids, owners, session_role)
}

/// Dispatches [`Feature::unrevocable_grants`] from a concrete `dialect` value.
pub(crate) fn unrevocable_grants<E: Features>(
    dialect: &E,
    changes: &ChangeSet,
    ids: &IdsFile,
    unrevocable: &[Unrevocable],
) -> anyhow::Result<ConnectedCheck> {
    E::GrantSafety::unrevocable_grants(dialect, changes, ids, unrevocable)
}

/// Checks ownership and revocability against the current scoped baseline.
pub(crate) fn baseline_grants<E: Features>(
    dialect: &E,
    plan: &SavedPlan,
    scoped: &pbps_diff::Scoped,
    unrevocable: &[pbps_db::catalog::Unrevocable],
) -> anyhow::Result<()> {
    owned_targets(
        dialect,
        &plan.changes,
        &plan.ids,
        &scoped.owners,
        &scoped.session_role,
    )?;
    // And whether *this* connection can take back what the plan revokes,
    // which `plan` asked of the connection it planned over (#1057). A plan
    // made as the owner and applied as a least-privilege deployer otherwise
    // passes the baseline and fails at its `REVOKE`, after earlier statements
    // of a staged run are already committed.
    unrevocable_grants(dialect, &plan.changes, &plan.ids, unrevocable)?;
    Ok(())
}

/// The default for an engine that does no connected grant checks.
#[allow(dead_code, reason = "available for engines that use the shared answer")]
pub(crate) struct Absent;

impl<E: crate::emission::Engine + PlanningDialect> Feature<E> for Absent {
    const PRESENT: bool = false;

    fn owned_targets(
        dialect: &E,
        _changes: &ChangeSet,
        _ids: &IdsFile,
        _owners: &BTreeMap<GrantTarget, RoleName>,
        _session_role: &RoleName,
    ) -> anyhow::Result<ConnectedCheck> {
        Ok(absent_owned_targets(dialect.name()))
    }

    fn unrevocable_grants(
        dialect: &E,
        changes: &ChangeSet,
        _ids: &IdsFile,
        _unrevocable: &[Unrevocable],
    ) -> anyhow::Result<ConnectedCheck> {
        absent_unrevocable_grants(dialect.name(), changes)
    }
}

#[allow(dead_code, reason = "no shipped engine names `Absent` here")]
pub(in crate::engine) fn absent_owned_targets(engine: &'static str) -> ConnectedCheck {
    // `owned_targets` selects the grants of a plan, which the permission
    // check above has already refused.
    not_applicable(engine, "owned_targets", "the plan grants nothing")
}

#[allow(dead_code, reason = "no shipped engine names `Absent` here")]
pub(in crate::engine) fn absent_unrevocable_grants(
    engine: &'static str,
    changes: &ChangeSet,
) -> anyhow::Result<ConnectedCheck> {
    anyhow::ensure!(
        !changes.changes.iter().any(|p| matches!(
            p.change,
            pbps_model::Change::Permission(pbps_model::GrantChange::Revoke { .. })
        )),
        "{engine} has no step that checks a revoke against the grants it could take away"
    );
    Ok(not_applicable(
        engine,
        "unrevocable_grants",
        "the plan revokes nothing",
    ))
}

/// SQL Server uses its ordinary grants and grantor-specific revokes.
pub(crate) struct Mssql;

impl Feature<pbps_mssql::Mssql> for Mssql {
    const PRESENT: bool = false;

    /// SQL Server grants to an object's owner like any other principal, and its
    /// reader carries no object owner. The owner map is empty on a reader that
    /// carries none, so the loop would find nothing anyway — named so that "this
    /// engine was not asked" reads differently from "this engine was asked and
    /// said no".
    fn owned_targets(
        _dialect: &pbps_mssql::Mssql,
        _changes: &ChangeSet,
        _ids: &IdsFile,
        _owners: &BTreeMap<GrantTarget, RoleName>,
        _session_role: &RoleName,
    ) -> anyhow::Result<ConnectedCheck> {
        Ok(ConnectedCheck {
            name: "owned_targets",
            engine: "SQL Server",
            status: "not_applicable",
            message: "SQL Server grants to an object's owner like any other principal, \
                      and this reader carries no object owner; the PostgreSQL check for a \
                      grant no `REVOKE` could ever undo does not apply"
                .to_owned(),
        })
    }

    /// SQL Server's `REVOKE` names its grantor with `AS`, and its reader carries
    /// no unrevocable grant.
    fn unrevocable_grants(
        _dialect: &pbps_mssql::Mssql,
        _changes: &ChangeSet,
        _ids: &IdsFile,
        _unrevocable: &[Unrevocable],
    ) -> anyhow::Result<ConnectedCheck> {
        Ok(ConnectedCheck {
            name: "unrevocable_grants",
            engine: "SQL Server",
            status: "not_applicable",
            message: "SQL Server's `REVOKE` names its grantor with `AS`, and this reader \
                      carries no unrevocable grant; the PostgreSQL check for a grant this \
                      connection could not take away does not apply"
                .to_owned(),
        })
    }
}

/// SQLite refuses plans that need grants or revokes.
pub(crate) struct Sqlite;

impl Feature<pbps_sqlite::dialect::Sqlite> for Sqlite {
    const PRESENT: bool = false;

    /// Does not exist on this engine: SQLite has no roles, object owners or
    /// grants; refuses if a plan grants anything.
    fn owned_targets(
        _dialect: &pbps_sqlite::dialect::Sqlite,
        changes: &ChangeSet,
        _ids: &IdsFile,
        _owners: &BTreeMap<pbps_model::GrantTarget, pbps_model::RoleName>,
        _session_role: &pbps_model::RoleName,
    ) -> anyhow::Result<ConnectedCheck> {
        let grants = has_change(changes, |c| {
            matches!(c, Change::Permission(pbps_model::GrantChange::Grant { .. }))
        });
        refuse_if(grants, "SQLite has no roles or grants")?;
        Ok(not_applicable(
            "SQLite",
            "owned_targets",
            "SQLite has no roles, object owners or grants",
        ))
    }

    /// Does not exist on this engine: SQLite has no grants or revokes; refuses
    /// if any are present.
    fn unrevocable_grants(
        _dialect: &pbps_sqlite::dialect::Sqlite,
        changes: &ChangeSet,
        _ids: &IdsFile,
        unrevocable: &[pbps_db::catalog::Unrevocable],
    ) -> anyhow::Result<ConnectedCheck> {
        let revokes = has_change(changes, |c| {
            matches!(
                c,
                Change::Permission(pbps_model::GrantChange::Revoke { .. })
            )
        });
        refuse_if(
            !unrevocable.is_empty() || revokes,
            "SQLite has no grants or revokes",
        )?;
        Ok(not_applicable(
            "SQLite",
            "unrevocable_grants",
            "SQLite has no grants or revokes",
        ))
    }
}

/// PostgreSQL checks ownership and revocability against the plan's catalog evidence.
pub(crate) struct Postgres;

impl Feature<pbps_pg::Postgres> for Postgres {
    const PRESENT: bool = true;

    /// Check the permissions this deployment will grant, not every permission in
    /// its recorded snapshot. A removal must not be refused for a grant it no
    /// longer issues. The server version is checked again on apply because a
    /// saved plan can travel between environments (DECISIONS 429).
    /// A declared grant whose grantee already owns its target (#261).
    ///
    /// # Why this is a refusal and not a plan
    ///
    /// The `GRANT` cannot change what the role holds. Measured on 18.6: an owner
    /// already holds every privilege on its own object with a `NULL` ACL, and
    /// granting one back only forces the engine to write the *whole* default set
    /// down — `relacl` becomes exactly `acldefault(r, owner)`, and a second grant
    /// changes nothing again. The pull then skips that entry, because the owner's
    /// is the zero point rather than a grant (DECISIONS 371), so the role reads
    /// back as holding nothing there and the differ emits the same `GRANT` on
    /// every plan. The apply runs it and its closing read refuses, having not
    /// achieved what it asked for.
    ///
    /// Recording the owner's entry as grants instead is the deadlock 371 exists
    /// to prevent: a declaration naming one permission would be short of the
    /// other seven, and every plan would revoke what ownership provides. So the
    /// declaration is refused, with the line to delete.
    ///
    /// # Why it is scoped to the declaration
    ///
    /// A managed role that owns objects and is granted nothing on them is an
    /// ordinary, plannable project. Only the grant is impossible, and only that
    /// is refused.
    // The complement is intentionally every change that does not create a
    // securable a grant can name.
    #[allow(clippy::wildcard_enum_match_arm)]
    fn owned_targets(
        _dialect: &pbps_pg::Postgres,
        changes: &ChangeSet,
        ids: &pbps_model::IdsFile,
        owners: &std::collections::BTreeMap<pbps_model::GrantTarget, pbps_model::RoleName>,
        session_role: &pbps_model::RoleName,
    ) -> anyhow::Result<ConnectedCheck> {
        // Who will own each target when the `GRANT` runs, which is not always who
        // owns it now. A plan that creates a target — or replaces one, which this
        // model spells as a drop and a create — leaves it owned by the role that
        // ran the statements, **measured** on 18.6: a table created in somebody
        // else's schema is owned by its creator, not by the schema's owner.
        //
        // Both directions matter. Asking the baseline about a replaced object
        // refuses a valid plan, because the old object's owner is gone with it;
        // asking it about a created one finds nothing and lets through the grant
        // whose closing read then refuses the apply.
        let created: std::collections::BTreeSet<pbps_model::GrantTarget> = changes
            .changes
            .iter()
            .filter_map(|planned| match &planned.change {
                pbps_model::Change::Table(pbps_model::TableChange::CreateTable {
                    name, ..
                }) => Some(pbps_model::GrantTarget::Object(name.clone())),
                pbps_model::Change::Module(pbps_model::ModuleChange::CreateModule {
                    id, ..
                }) => {
                    match id {
                        pbps_model::ModuleId::Routine(r) => {
                            Some(pbps_model::GrantTarget::Routine(r.clone()))
                        }
                        pbps_model::ModuleId::Named(n) => {
                            Some(pbps_model::GrantTarget::Object(n.clone()))
                        }
                        // A trigger is not a securable a grant can name.
                        pbps_model::ModuleId::Trigger { .. } => None,
                    }
                }
                // Every other change either leaves the target where it was or
                // takes it away, and a grant on something this plan drops is a
                // different finding.
                _ => None,
            })
            .collect();

        // A rename moves the target without changing who owns it, and the grant
        // beside it in the same plan names the object as the plan leaves it. The
        // owner map is keyed by what the read saw, so the question has to be
        // asked under the earlier name.
        //
        // Only tables: a module is replaced rather than renamed, and a role this
        // dialect does not manage is renamed in the cluster before the plan is
        // built, so the read already knows it under its new name (DECISIONS 377).
        let names = pbps_model::plan_names::PlanNames::of(&changes.changes, ids)?;

        let mut impossible = Vec::new();
        for planned in &changes.changes {
            let pbps_model::Change::Permission(pbps_model::GrantChange::Grant {
                role,
                target,
                permissions,
            }) = &planned.change
            else {
                continue;
            };
            // An owner neither the plan nor the read supplies is an object this
            // read did not cover. Absent, not empty — and not something this
            // check can refuse on.
            let sequence_created = if let pbps_model::GrantTarget::Sequence(c) = target {
                created.contains(&pbps_model::GrantTarget::Object(c.table.clone()))
                    || changes.changes.iter().any(|p| {
                        if let pbps_model::Change::Column(pbps_model::ColumnChange::AddColumn {
                            table,
                            name,
                            ..
                        }) = &p.change
                        {
                            return table == &c.table && name == &c.name;
                        }
                        if let pbps_model::Change::Column(
                            pbps_model::ColumnChange::AlterColumnNumbering {
                                column, from, to, ..
                            },
                        ) = &p.change
                        {
                            return column == c
                                && !matches!(from, pbps_model::ValueSource::Sequence(_))
                                && matches!(to, pbps_model::ValueSource::Sequence(_));
                        }
                        false
                    })
            } else {
                false
            };
            let owner = if created.contains(target) || sequence_created {
                (!session_role.raw().is_empty()).then_some(session_role)
            } else {
                owners.get(&stored_grant_target(&names, target))
            };
            if owner == Some(role) {
                let when = if created.contains(target) || sequence_created {
                    format!(
                        "role `{role}` will own `{target}`, because this plan creates it and \
                             the role that runs the statements owns what they create (measured)",
                        role = role.shown(),
                        target = target.shown(),
                    )
                } else {
                    format!(
                        "role `{role}` owns `{target}`",
                        role = role.shown(),
                        target = target.shown(),
                    )
                };
                impossible.push(format!(
                    "{when}, so `{}` on it is a grant that cannot change what the role holds: an \
                     owner already holds every privilege on its own object, and this engine \
                     records the whole default set rather than the one permission (ADR-0010 §1, \
                     measured). The pull reads that entry as the zero point rather than a grant \
                     (DECISIONS 371), so nothing would ever satisfy this line — delete it from \
                     role `{role}`",
                    permissions
                        .iter()
                        .map(|p| p.as_str())
                        .collect::<Vec<_>>()
                        .join(", "),
                    role = role.shown(),
                ));
            }
        }
        if !impossible.is_empty() {
            anyhow::bail!("owned_targets (PostgreSQL): {}", impossible.join("\n"));
        }
        Ok(ConnectedCheck {
            name: "owned_targets",
            engine: "PostgreSQL",
            status: "passed",
            message: "no declared grant names a target its own grantee owns".to_owned(),
        })
    }

    /// Refuse a plan that revokes a grant no `REVOKE` from this connection could
    /// take away (#251).
    ///
    /// Asked of the plan rather than of the read, and that is the whole point.
    /// The grants are ordinary ones: a declaration that *keeps* one is satisfied
    /// by the database exactly as it stands, and dropping them from the pull
    /// instead refused every connected command over the database — `baseline`
    /// included — for a plan that emits no statement at all.
    ///
    /// The other direction has nothing downstream to catch it. A `REVOKE` whose
    /// grantor the engine does not select reports success with the entry still
    /// standing, and the apply's read-back does not notice: measured, it exited 0
    /// and recorded the narrowing as converged (#700). So this is the only place
    /// that answer can be given, and it is given before a statement runs.
    #[allow(clippy::wildcard_enum_match_arm)]
    fn unrevocable_grants(
        _dialect: &pbps_pg::Postgres,
        changes: &ChangeSet,
        ids: &pbps_model::IdsFile,
        unrevocable: &[pbps_db::catalog::Unrevocable],
    ) -> anyhow::Result<ConnectedCheck> {
        // A rename moves the target without changing who granted what on it, and
        // the `Revoke` beside it in the same plan names the object as the plan
        // leaves it — while this list is keyed by what the read saw. The same
        // translation `owned_targets` makes, for the same reason: without it a
        // plan that renames and narrows in one step passes a check that would
        // refuse either step alone.
        //
        // Only tables, again: a module is replaced rather than renamed, and a
        // schema this dialect does not rename cannot move under a grant.
        let names = pbps_model::plan_names::PlanNames::of(&changes.changes, ids)?;

        let mut impossible = Vec::new();
        for planned in &changes.changes {
            let pbps_model::Change::Permission(pbps_model::GrantChange::Revoke {
                role,
                target,
                permissions,
            }) = &planned.change
            else {
                continue;
            };
            let read_as = stored_grant_target(&names, target);
            for found in unrevocable {
                if &found.role == role
                    && found.target == read_as
                    && permissions.contains(&found.permission)
                {
                    impossible.push(format!("role {role}: {}", found.why, role = role.shown(),));
                }
            }
        }
        if !impossible.is_empty() {
            anyhow::bail!("unrevocable_grants (PostgreSQL): {}", impossible.join("\n"));
        }
        Ok(ConnectedCheck {
            name: "unrevocable_grants",
            engine: "PostgreSQL",
            status: "passed",
            message: "every permission this plan revokes is one a `REVOKE` from this connection \
                      would carry the grantor of"
                .to_owned(),
        })
    }
}

/// Grants on modules and schemas retain their catalog identity; only an
/// object tracked as a table participates in the plan's table renames.
fn stored_grant_target(
    names: &pbps_model::plan_names::PlanNames<'_>,
    target: &pbps_model::GrantTarget,
) -> pbps_model::GrantTarget {
    if let pbps_model::GrantTarget::Sequence(column) = target
        && let Some(stored) = names.stored_column(column, pbps_model::plan_names::At::End)
    {
        return pbps_model::GrantTarget::Sequence(stored);
    }
    if let pbps_model::GrantTarget::Object(table) = target
        && let Some(stored) = names.stored(table, pbps_model::plan_names::At::End)
    {
        return pbps_model::GrantTarget::Object(stored);
    }
    target.clone()
}

#[cfg(test)]
mod tests {
    use super::*;
    use pbps_model::{
        GrantChange, Permission, PlanBaseline, PlanOrigin, PlannedChange, Schema, TableChange,
        TableName, Uid, UidKind,
    };

    fn table() -> TableName {
        TableName::new("app", "t")
    }

    fn plan(changes: impl IntoIterator<Item = Change>) -> ChangeSet {
        ChangeSet {
            changes: changes.into_iter().map(PlannedChange::new).collect(),
        }
    }

    fn grant() -> Change {
        Change::Permission(GrantChange::Grant {
            role: RoleName::new("owner"),
            target: GrantTarget::Object(table()),
            permissions: [Permission::Select].into(),
        })
    }

    fn revoke() -> Change {
        Change::Permission(GrantChange::Revoke {
            role: RoleName::new("reader"),
            target: GrantTarget::Object(table()),
            permissions: [Permission::Select].into(),
        })
    }

    fn unselectable_grantor() -> Unrevocable {
        Unrevocable {
            role: RoleName::new("reader"),
            target: GrantTarget::Object(table()),
            permission: Permission::Select,
            why: "the session cannot revoke the stored grant".into(),
        }
    }

    fn check_row(row: ConnectedCheck, name: &str, engine: &str, status: &str, message: &str) {
        assert_eq!((row.name, row.engine, row.status), (name, engine, status));
        assert_eq!(row.message, message);
    }

    fn postgres_owner_refusal(when: &str) -> String {
        format!(
            "owned_targets (PostgreSQL): {when}, so `select` on it is a grant that cannot change \
             what the role holds: an owner already holds every privilege on its own object, and \
             this engine records the whole default set rather than the one permission (ADR-0010 \
             §1, measured). The pull reads that entry as the zero point rather than a grant \
             (DECISIONS 371), so nothing would ever satisfy this line — delete it from role `owner`"
        )
    }

    #[test]
    fn only_postgres_checks_grants_against_catalog_evidence() {
        assert!(is_present::<pbps_pg::Postgres>());
        assert!(!is_present::<pbps_mssql::Mssql>());
        assert!(!is_present::<pbps_sqlite::dialect::Sqlite>());
    }

    #[test]
    fn absent_reports_no_owner_or_revoke_step_for_an_empty_plan() {
        check_row(
            absent_owned_targets("thirdsql"),
            "owned_targets",
            "thirdsql",
            "not_applicable",
            "thirdsql has no step for this check: the plan grants nothing",
        );
        check_row(
            absent_unrevocable_grants("thirdsql", &ChangeSet::default()).expect("no revokes"),
            "unrevocable_grants",
            "thirdsql",
            "not_applicable",
            "thirdsql has no step for this check: the plan revokes nothing",
        );
    }

    #[test]
    fn absent_refuses_revoke_without_a_connected_check() {
        let error = absent_unrevocable_grants("thirdsql", &plan([revoke()]))
            .expect_err("the default must refuse a revoke");
        assert_eq!(
            error.to_string(),
            "thirdsql has no step that checks a revoke against the grants it could take away"
        );
    }

    #[test]
    fn sql_server_reports_its_own_grant_and_revoke_semantics() {
        let dialect = pbps_mssql::Mssql;
        let changes = plan([grant(), revoke()]);
        let ids = IdsFile::default();
        let owner = RoleName::new("owner");
        let owners = BTreeMap::from([(GrantTarget::Object(table()), owner.clone())]);
        check_row(
            owned_targets(&dialect, &changes, &ids, &owners, &owner)
                .expect("SQL Server grants to an owner normally"),
            "owned_targets",
            "SQL Server",
            "not_applicable",
            "SQL Server grants to an object's owner like any other principal, and this reader \
             carries no object owner; the PostgreSQL check for a grant no `REVOKE` could ever \
             undo does not apply",
        );
        check_row(
            unrevocable_grants(&dialect, &changes, &ids, &[unselectable_grantor()])
                .expect("SQL Server can name the grantor"),
            "unrevocable_grants",
            "SQL Server",
            "not_applicable",
            "SQL Server's `REVOKE` names its grantor with `AS`, and this reader carries no \
             unrevocable grant; the PostgreSQL check for a grant this connection could not take \
             away does not apply",
        );
    }

    #[test]
    fn sqlite_reports_no_grant_checks_for_an_empty_plan() {
        let dialect = pbps_sqlite::dialect::Sqlite::default();
        let changes = ChangeSet::default();
        let ids = IdsFile::default();
        check_row(
            owned_targets(
                &dialect,
                &changes,
                &ids,
                &BTreeMap::new(),
                &RoleName::new(""),
            )
            .expect("SQLite has no grant to check"),
            "owned_targets",
            "SQLite",
            "not_applicable",
            "SQLite has no step for this check: SQLite has no roles, object owners or grants",
        );
        check_row(
            unrevocable_grants(&dialect, &changes, &ids, &[])
                .expect("SQLite has no revoke to check"),
            "unrevocable_grants",
            "SQLite",
            "not_applicable",
            "SQLite has no step for this check: SQLite has no grants or revokes",
        );
    }

    #[test]
    fn sqlite_refuses_grants_revokes_and_unrevocable_evidence() {
        let dialect = pbps_sqlite::dialect::Sqlite::default();
        let ids = IdsFile::default();
        let owner = owned_targets(
            &dialect,
            &plan([grant()]),
            &ids,
            &BTreeMap::new(),
            &RoleName::new(""),
        )
        .expect_err("SQLite refuses grants");
        assert_eq!(owner.to_string(), "SQLite has no roles or grants");
        let revoke = unrevocable_grants(&dialect, &plan([revoke()]), &ids, &[])
            .expect_err("SQLite refuses revokes");
        let evidence = unrevocable_grants(
            &dialect,
            &ChangeSet::default(),
            &ids,
            &[unselectable_grantor()],
        )
        .expect_err("SQLite refuses unrevocable grant evidence");
        assert_eq!(revoke.to_string(), "SQLite has no grants or revokes");
        assert_eq!(evidence.to_string(), "SQLite has no grants or revokes");
    }

    #[test]
    fn postgres_passes_a_plan_without_grants_or_revokes() {
        let dialect = pbps_pg::Postgres::new();
        let changes = ChangeSet::default();
        let ids = IdsFile::default();
        check_row(
            owned_targets(
                &dialect,
                &changes,
                &ids,
                &BTreeMap::new(),
                &RoleName::new("owner"),
            )
            .expect("no grant to an owner"),
            "owned_targets",
            "PostgreSQL",
            "passed",
            "no declared grant names a target its own grantee owns",
        );
        check_row(
            unrevocable_grants(&dialect, &changes, &ids, &[unselectable_grantor()])
                .expect("a grant is harmless when the plan keeps it"),
            "unrevocable_grants",
            "PostgreSQL",
            "passed",
            "every permission this plan revokes is one a `REVOKE` from this connection would \
             carry the grantor of",
        );
    }

    #[test]
    fn postgres_baseline_checks_owners_before_unrevocable_grantors() {
        let dialect = pbps_pg::Postgres::new();
        let plan = SavedPlan::new(
            PlanOrigin::Database,
            "postgres",
            "2026-10-22",
            PlanBaseline {
                description: "fixture".into(),
                checksum: "fixture".into(),
                database_collation: None,
                time_zone: None,
            },
            plan([grant(), revoke()]),
            IdsFile::default(),
        );
        let mut scoped = pbps_diff::scope(
            &Schema::default(),
            &plan.ids,
            &Default::default(),
            &Default::default(),
        );
        scoped
            .owners
            .insert(GrantTarget::Object(table()), RoleName::new("owner"));
        let unrevocable = [unselectable_grantor()];
        let owner = baseline_grants(&dialect, &plan, &scoped, &unrevocable)
            .expect_err("PostgreSQL refuses the grant to its owner first");
        assert_eq!(
            owner.to_string(),
            postgres_owner_refusal("role `owner` owns `app.t`")
        );
        scoped.owners.clear();
        let revoke = baseline_grants(&dialect, &plan, &scoped, &unrevocable)
            .expect_err("PostgreSQL also refuses the unreachable grantor");
        assert_eq!(
            revoke.to_string(),
            "unrevocable_grants (PostgreSQL): role reader: the session cannot revoke the stored grant"
        );
    }

    #[test]
    fn postgres_refuses_grants_to_the_role_that_will_own_a_new_target() {
        let dialect = pbps_pg::Postgres::new();
        let uid = Uid::derived(UidKind::Table, "app.t", 0);
        let ids = IdsFile {
            tables: [(uid.clone(), table())].into(),
            ..IdsFile::default()
        };
        let changes = plan([
            Change::Table(TableChange::CreateTable {
                uid,
                name: table(),
                table: Box::default(),
                beside_default: None,
                moves_at_most: None,
            }),
            grant(),
        ]);
        let error = owned_targets(
            &dialect,
            &changes,
            &ids,
            &BTreeMap::new(),
            &RoleName::new("owner"),
        )
        .expect_err("PostgreSQL grants cannot alter a new owner's default ACL");
        assert_eq!(
            error.to_string(),
            postgres_owner_refusal(
                "role `owner` will own `app.t`, because this plan creates it and the role that \
                 runs the statements owns what they create (measured)"
            )
        );
    }

    #[test]
    fn postgres_propagates_invalid_plan_identities_for_both_checks() {
        let dialect = pbps_pg::Postgres::new();
        let ids = IdsFile {
            version: 99,
            ..IdsFile::default()
        };
        let owner = owned_targets(
            &dialect,
            &plan([grant()]),
            &ids,
            &BTreeMap::new(),
            &RoleName::new("owner"),
        )
        .expect_err("PostgreSQL needs valid owner identities");
        let revoke = unrevocable_grants(&dialect, &plan([revoke()]), &ids, &[])
            .expect_err("PostgreSQL needs valid grantor identities");
        let expected = format!(
            "invalid final identities: the identity file is version 99, but this tool only supports {}",
            IdsFile::default().version
        );
        assert_eq!(owner.to_string(), expected);
        assert_eq!(revoke.to_string(), expected);
    }
}
