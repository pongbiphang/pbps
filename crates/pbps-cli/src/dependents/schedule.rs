//! The one entry point that finishes a plan's order after the differ sorted it
//! (#1955, DEC-1955.1).
//!
//! Every place that shows or runs a plan used to remember which reordering
//! passes to run. `plan --db` ran them all, bootstrap re-ran three, and the
//! offline preview ran none, so the preview of a new table whose default calls
//! a new function put the table first (#1598). [`schedule`] holds the list
//! once: a caller gives it the plan, what the declarations say, and whatever
//! it has read from a catalog, and gets back the plan in the order `plan --db`
//! would give it from the same facts.
//!
//! This module adapts CLI facts to `pbps_diff::order::deployment::schedule`,
//! which owns the pure passes and completed-plan authority (DEC-1959.5).
//!
//! This changes which call sites order a plan, not how a plan is ordered: the
//! passes run in `plan --db`'s order, and a caller that supplies the same
//! facts gets the order it always got.

use pbps_diff::order::PlanningPlan;
use std::collections::BTreeMap;
#[cfg(test)]
use std::collections::BTreeSet;
use std::fmt;

#[cfg(test)]
use pbps_dialect::Dialect;
#[cfg(test)]
use pbps_model::{Change, ChangeSet};
use pbps_model::{ModuleDeps, ModuleId, Schema};
use pbps_pg::modules::Dependent;

use super::Sources;

/// What the declarations and the baseline say. None of it needs a database, so
/// every caller has it, the offline preview included.
#[derive(Clone, Copy)]
pub(crate) struct Declarations<'a> {
    /// The declared schema.
    pub schema: &'a Schema,
    /// The baseline the plan departs from and the identities the plan ends in.
    pub sources: Sources<'a>,
    /// The `depends_on:` annotations the identifier scan cannot see.
    pub annotations: &'a pbps_model::object_ref::Annotations,
}

impl Declarations<'_> {
    /// The module-to-module edges the passes read (see the differ's twin).
    pub(crate) fn module_deps(&self) -> ModuleDeps {
        self.annotations.modules(self.schema)
    }
}

/// What a module drop's catalog dependents are, per dropped module, deepest
/// first (`modules::dependents`).
pub(crate) type ModuleDependents = BTreeMap<ModuleId, Vec<Dependent>>;

/// The members of each role the plan drops, by role name.
pub(crate) type RoleMembers = BTreeMap<pbps_model::RoleName, Vec<pbps_model::RoleName>>;

/// What a caller has read from a catalog. A fact is `Some` once it was read,
/// even when what was read is empty; `None` means nobody asked. The two never
/// share a representation, so a pass cannot take a database that was never
/// consulted for one that holds nothing. `Facts::default()` is the offline
/// case: no catalog, so no fact.
#[derive(Clone, Copy, Default)]
pub(crate) struct Facts<'a> {
    module_dependents: Option<&'a ModuleDependents>,
    role_members: Option<&'a RoleMembers>,
    policy_dependents: Option<&'a crate::row_security::PolicyDependents>,
    membership_catalog: Option<&'a pbps_model::operation::MembershipCatalog>,
}

impl<'a> Facts<'a> {
    /// The same facts, in the form the pure schedule takes.
    fn owned(&self) -> pbps_diff::order::deployment::schedule::Facts<'a> {
        let mut read = pbps_diff::order::deployment::schedule::Facts::default();
        if let Some(found) = self.module_dependents {
            read = read.with_module_dependents(found);
        }
        if let Some(found) = self.role_members {
            read = read.with_role_members(found);
        }
        if let Some(found) = self.policy_dependents {
            read = read.with_policy_dependents(found);
        }
        if let Some(found) = self.membership_catalog {
            read = read.with_membership_catalog(found);
        }
        read
    }

    /// The stored columns of the partition families a plan moves while it
    /// changes their parents' columns, as read.
    pub(crate) fn with_membership_catalog(
        self,
        stored: &'a pbps_model::operation::MembershipCatalog,
    ) -> Self {
        Self {
            membership_catalog: Some(stored),
            ..self
        }
    }

    /// The dependents of every module the plan drops or rebuilds, as read.
    pub(crate) fn with_module_dependents(self, found: &'a ModuleDependents) -> Self {
        Self {
            module_dependents: Some(found),
            ..self
        }
    }

    /// Exact policies on each edited column, including successful empty reads.
    pub(crate) fn with_policy_dependents(
        self,
        policies: &'a crate::row_security::PolicyDependents,
    ) -> Self {
        Self {
            policy_dependents: Some(policies),
            ..self
        }
    }

    /// The members of every role the plan drops, as read. A dropped role the
    /// map does not name has none.
    pub(crate) fn with_role_members(self, members: &'a RoleMembers) -> Self {
        Self {
            role_members: Some(members),
            ..self
        }
    }
}

/// Why no order performs the plan, or why it could not be formed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Refusal(String);

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Refusal {}

/// Finishes the order of `changes`: every pass that reorders a plan after the
/// differ, in the order `plan --db` runs them. A pass that needs a fact `facts`
/// does not hold is skipped and named in [`Scheduled::skipped`]; it is never
/// run over an empty read.
///
/// The plan is taken and returned rather than edited, so a refusal leaves no
/// half-ordered plan behind.
pub(crate) fn schedule<S: pbps_diff::order::RouteState<D>, D: crate::emission::Engine>(
    cs: PlanningPlan<S>,
    declared: &Declarations<'_>,
    facts: &Facts<'_>,
    dialect: &D,
) -> Result<pbps_diff::order::deployment::schedule::Scheduled<S, D>, Refusal> {
    // Offline previews may write artifacts without emitting SQL. Refuse the
    // same consumed USING/copy expressions before either planning route writes.
    for planned in &cs.changes().changes {
        pbps_diff::conversion::check_change(&planned.change, dialect)
            .map_err(|error| Refusal(error.to_string()))?;
    }
    use pbps_diff::order::deployment as owned;
    let declarations = owned::schedule::Declarations {
        schema: declared.schema,
        sources: owned::Sources {
            before: declared.sources.before,
            after: declared.sources.after,
        },
        annotations: declared.annotations,
    };
    let read = facts.owned();
    owned::schedule::schedule(cs, &declarations, &read, dialect)
        .map_err(|why| Refusal(why.to_string()))
}

#[cfg(test)]
pub(crate) fn schedule_fixture<S: pbps_diff::order::RouteState<dyn Dialect>>(
    cs: PlanningPlan<S>,
    declared: &Declarations<'_>,
    facts: &Facts<'_>,
    dialect: &(dyn crate::certified_fixture::FixtureEmission + 'static),
) -> Result<pbps_diff::order::deployment::schedule::Scheduled<S, dyn Dialect>, Refusal> {
    use pbps_diff::order::deployment as owned;
    let declarations = owned::schedule::Declarations {
        schema: declared.schema,
        sources: owned::Sources {
            before: declared.sources.before,
            after: declared.sources.after,
        },
        annotations: declared.annotations,
    };
    let read = facts.owned();
    owned::schedule::schedule_semantic(cs, &declarations, &read, dialect)
        .map_err(|why| Refusal(why.to_string()))
}

#[cfg(test)]
mod tests {
    use super::schedule_fixture as schedule;
    use super::*;
    use pbps_diff::order::deployment::schedule::Skipped;
    use pbps_model::ColumnChange;
    use pbps_model::ConstraintChange;
    use pbps_model::GrantChange;
    use pbps_model::ModuleChange;
    use pbps_model::PolicyChange;
    use pbps_model::RoleChange;
    use pbps_model::TableChange;
    use pbps_model::TablePropertyChange;
    use pbps_model::{
        Column, ColumnRef, Generated, IdsFile, Module, ModuleKind, PlannedChange, Table, TableName,
        Uid, UidKind, ValueSource,
    };
    use pbps_pg::modules::Holds;

    fn pg() -> pbps_pg::Postgres {
        pbps_pg::Postgres::new()
    }

    fn id(s: &str) -> ModuleId {
        s.parse().unwrap()
    }

    fn function(definition: &str) -> Module {
        Module {
            kind: ModuleKind::Function,
            description: None,
            definition: definition.into(),
            options: Default::default(),
        }
    }

    fn column(source: ValueSource) -> Column {
        let mut column = Column::new("integer".parse().unwrap());
        column.value_source = source;
        column
    }

    /// Two new functions and three new tables: one whose default calls the
    /// first, one whose generated column calls the second, and one that calls
    /// nothing.
    fn declarations() -> (Schema, IdsFile) {
        let mut schema = Schema::default();
        schema.modules.insert(
            id("app.zz()"),
            function("() RETURNS integer LANGUAGE sql IMMUTABLE AS $$ SELECT 1 $$"),
        );
        schema.modules.insert(
            id("app.zz_double(integer)"),
            function("(i integer) RETURNS integer LANGUAGE sql IMMUTABLE AS $$ SELECT i * 2 $$"),
        );
        let mut ids = IdsFile::default();
        for (name, extra) in [
            (
                "dflt",
                Some(("note", ValueSource::Default("app.zz()".into()))),
            ),
            (
                "gen",
                Some((
                    "g",
                    ValueSource::Generated(Generated {
                        expression: "app.zz_double(id)".into(),
                        stored: true,
                    }),
                )),
            ),
            ("a_plain", None),
        ] {
            let table = TableName::new("app", name);
            let mut shape = Table::default();
            shape.columns.insert("id".into(), column(ValueSource::None));
            ids.columns.insert(
                Uid::derived(UidKind::Column, &format!("app.{name}.id"), 0),
                ColumnRef::new(table.clone(), "id"),
            );
            if let Some((extra, source)) = extra {
                shape.columns.insert(extra.into(), column(source));
                ids.columns.insert(
                    Uid::derived(UidKind::Column, &format!("app.{name}.{extra}"), 0),
                    ColumnRef::new(table.clone(), extra),
                );
            }
            ids.tables.insert(
                Uid::derived(UidKind::Table, &format!("app.{name}"), 0),
                table.clone(),
            );
            schema.tables.insert(table, shape);
        }
        (schema, ids)
    }

    fn differ_order(schema: &Schema, ids: &IdsFile) -> pbps_diff::order::DiffPlan {
        pbps_diff::diff(
            pbps_diff::Side {
                schema: &Schema::default(),
                ids: &IdsFile::default(),
            },
            pbps_diff::Side { schema, ids },
            &pg(),
            &pbps_model::Hints::default(),
        )
        .unwrap()
    }

    fn scheduled<S: pbps_diff::order::RouteState<dyn Dialect>>(
        cs: PlanningPlan<S>,
        schema: &Schema,
        ids: &IdsFile,
        facts: &Facts<'_>,
    ) -> Result<pbps_diff::order::deployment::schedule::Scheduled<S, dyn Dialect>, Refusal> {
        schedule(
            cs,
            &Declarations {
                schema,
                sources: Sources {
                    before: pbps_diff::Side {
                        schema: &Schema::default(),
                        ids: &IdsFile::default(),
                    },
                    after: ids,
                },
                annotations: &Default::default(),
            },
            facts,
            &pg(),
        )
    }

    #[test]
    fn policy_owner_drops_preserve_column_name_handovers_and_distinguish_unread_facts() {
        let input = TableName::new("app", "input");
        let renamed = TableName::new("app", "renamed");
        let owner = TableName::new("app", "owner");
        let input_uid = Uid::derived(UidKind::Table, "input", 0);
        let owner_uid = Uid::derived(UidKind::Table, "owner", 0);
        let replacement_uid = Uid::derived(UidKind::Table, "replacement", 0);
        let target_uid = Uid::derived(UidKind::Column, "target", 0);
        let mut before = Schema::default();
        before.tables.insert(
            input.clone(),
            Table {
                columns: [("target".into(), column(ValueSource::None))].into(),
                ..Default::default()
            },
        );
        before.tables.insert(
            owner.clone(),
            Table {
                row_policies: [(
                    "cross_table".into(),
                    pbps_model::RowPolicy {
                        using: Some("EXISTS(SELECT FROM app.input WHERE target > 0)".into()),
                        ..Default::default()
                    },
                )]
                .into(),
                ..Default::default()
            },
        );
        let mut ids = IdsFile::default();
        ids.tables.insert(input_uid.clone(), input.clone());
        ids.tables.insert(owner_uid.clone(), owner.clone());
        ids.columns
            .insert(target_uid.clone(), input.column("target"));
        for retype in [false, true] {
            let edit = if retype {
                Change::Column(ColumnChange::AlterColumnType {
                    uid: target_uid.clone(),
                    column: input.column("target"),
                    from: "integer".parse().unwrap(),
                    to: "bigint".parse().unwrap(),
                    through_external_partitions: false,
                    from_nullable: true,
                    to_nullable: true,
                    from_collation: None,
                    to_collation: None,
                    using: None,
                })
            } else {
                Change::Column(ColumnChange::DropColumn {
                    uid: target_uid.clone(),
                    column: input.column("target"),
                })
            };
            let changes = ChangeSet {
                changes: vec![
                    edit,
                    Change::Table(TableChange::RenameTable {
                        uid: input_uid.clone(),
                        from: input.clone(),
                        to: renamed.clone(),
                        defaults: vec![],
                    }),
                    Change::Table(TableChange::DropTable {
                        uid: owner_uid.clone(),
                        name: owner.clone(),
                        detach_from: None,
                    }),
                    Change::Table(TableChange::CreateTable {
                        uid: replacement_uid.clone(),
                        name: input.clone(),
                        table: Box::default(),
                        beside_default: None,
                        moves_at_most: None,
                    }),
                ]
                .into_iter()
                .map(PlannedChange::new)
                .collect(),
            };
            let mut after = Schema::default();
            let mut shape = before.tables[&input].clone();
            if retype {
                shape.columns["target"].ty = "bigint".parse().unwrap();
            } else {
                shape.columns.shift_remove("target");
            }
            after.tables.insert(renamed.clone(), shape);
            after.tables.insert(input.clone(), Table::default());
            let mut final_ids = ids.clone();
            final_ids.tables.remove(&owner_uid);
            final_ids.tables.insert(input_uid.clone(), renamed.clone());
            final_ids
                .tables
                .insert(replacement_uid.clone(), input.clone());
            if retype {
                final_ids
                    .columns
                    .insert(target_uid.clone(), renamed.column("target"));
            } else {
                final_ids.columns.remove(&target_uid);
            }
            let declared = Declarations {
                schema: &after,
                sources: Sources {
                    before: pbps_diff::Side {
                        schema: &before,
                        ids: &ids,
                    },
                    after: &final_ids,
                },
                annotations: &Default::default(),
            };
            let offline = schedule(
                pbps_diff::order::propose(changes.clone()),
                &declared,
                &Facts::default(),
                &pg(),
            )
            .unwrap();
            assert_eq!(offline.skipped, [Skipped::PolicyDependents]);
            assert_eq!(offline.skipped[0].id(), "plan.policy-dependents-unread");
            assert_eq!(offline.changes, changes);
            assert!(
                schedule(
                    pbps_diff::order::propose(changes.clone()),
                    &declared,
                    &Facts::default().with_policy_dependents(&BTreeMap::new()),
                    &pg()
                )
                .unwrap_err()
                .to_string()
                .contains("were not read")
            );
            let empty = [
                (target_uid.clone(), vec![]),
                (input_uid.clone(), vec![]),
                (owner_uid.clone(), vec![]),
            ]
            .into();
            let no_policy = schedule(
                pbps_diff::order::propose(changes.clone()),
                &declared,
                &Facts::default().with_policy_dependents(&empty),
                &pg(),
            )
            .unwrap();
            assert!(no_policy.skipped.is_empty());
            assert_eq!(no_policy.changes, changes);
            let found = [
                (
                    target_uid.clone(),
                    vec![pbps_pg::modules::PolicyDependent {
                        table: owner.clone(),
                        name: "cross_table".into(),
                    }],
                ),
                // The same external policy also changes its deparse when
                // the referenced table is renamed, so its owner releases
                // both catalog bindings before either edit.
                (
                    input_uid.clone(),
                    vec![pbps_pg::modules::PolicyDependent {
                        table: owner.clone(),
                        name: "cross_table".into(),
                    }],
                ),
                (owner_uid.clone(), vec![]),
            ]
            .into();
            let facts = Facts::default().with_policy_dependents(&found);
            let ordered = schedule(
                pbps_diff::order::propose(changes.clone()),
                &declared,
                &facts,
                &pg(),
            )
            .unwrap();
            assert_eq!(
                ordered
                    .changes
                    .changes
                    .iter()
                    .map(|p| &p.change)
                    .collect::<Vec<_>>(),
                [2, 0, 1, 3].map(|i| &changes.changes[i].change)
            );
            pbps_diff::order::row_security::check_releases(&ordered.changes, &final_ids, &found)
                .unwrap();
            assert!(
                pbps_diff::order::row_security::check_releases(&changes, &final_ids, &found)
                    .unwrap_err()
                    .to_string()
                    .contains("must precede")
            );
        }
    }

    #[test]
    fn whole_table_policy_chains_are_ordered_and_cycles_are_named() {
        let tables: Vec<_> = ["a", "m", "z"]
            .map(|name| TableName::new("app", name))
            .into();
        let uids: Vec<_> = ["a", "m", "z"]
            .map(|name| Uid::derived(UidKind::Table, name, 0))
            .into();
        let before = Schema {
            tables: tables
                .iter()
                .map(|t| (t.clone(), Table::default()))
                .collect(),
            ..Default::default()
        };
        let ids = IdsFile {
            tables: uids.iter().cloned().zip(tables.iter().cloned()).collect(),
            ..Default::default()
        };
        let changes = ChangeSet {
            changes: uids
                .iter()
                .zip(&tables)
                .map(|(uid, table)| {
                    PlannedChange::new(Change::Table(TableChange::DropTable {
                        uid: uid.clone(),
                        name: table.clone(),
                        detach_from: None,
                    }))
                })
                .collect(),
        };
        let after = Schema::default();
        let final_ids = IdsFile::default();
        let deps = pbps_model::object_ref::Annotations::default();
        let declared = Declarations {
            schema: &after,
            sources: Sources {
                before: pbps_diff::Side {
                    schema: &before,
                    ids: &ids,
                },
                after: &final_ids,
            },
            annotations: &deps,
        };
        let policy = |owner: usize, name: &str| pbps_pg::modules::PolicyDependent {
            table: tables[owner].clone(),
            name: name.into(),
        };
        let mut found: crate::row_security::PolicyDependents = [
            (uids[0].clone(), vec![policy(2, "reads_a")]),
            (uids[1].clone(), vec![policy(1, "own_predicate")]),
            (uids[2].clone(), vec![policy(1, "reads_z")]),
        ]
        .into();
        let ordered = schedule(
            pbps_diff::order::propose(changes.clone()),
            &declared,
            &Facts::default().with_policy_dependents(&found),
            &pg(),
        )
        .unwrap();
        assert_eq!(
            ordered
                .changes
                .changes
                .iter()
                .map(|p| p.change.table().unwrap())
                .collect::<Vec<_>>(),
            [&tables[1], &tables[2], &tables[0]]
        );
        pbps_diff::order::row_security::check_releases(&ordered.changes, &final_ids, &found)
            .unwrap();
        assert!(
            pbps_diff::order::row_security::check_releases(&changes, &final_ids, &found).is_err()
        );
        let mut retained = changes.clone();
        retained.changes.remove(1);
        let error = schedule(
            pbps_diff::order::propose(retained),
            &declared,
            &Facts::default().with_policy_dependents(&found),
            &pg(),
        )
        .unwrap_err()
        .to_string();
        assert!(
            error.contains("reads_z") && error.contains("explicitly remove or replace"),
            "{error}"
        );
        found
            .get_mut(&uids[1])
            .unwrap()
            .push(policy(0, "closes_cycle"));
        let error = schedule(
            pbps_diff::order::propose(changes),
            &declared,
            &Facts::default().with_policy_dependents(&found),
            &pg(),
        )
        .unwrap_err()
        .to_string();
        assert!(
            error.contains("wait on one another") && error.contains("closes_cycle"),
            "{error}"
        );
    }

    #[test]
    fn row_security_setup_follows_modules_after_scheduling() {
        let (mut schema, ids) = declarations();
        let table = schema
            .tables
            .get_mut(&TableName::new("app", "a_plain"))
            .unwrap();
        table.row_security.enabled = true;
        table.row_policies.insert(
            "p".into(),
            pbps_model::RowPolicy {
                using: Some("app.zz() > 0".into()),
                ..Default::default()
            },
        );
        let mut changes = differ_order(&schema, &ids).changes().clone();
        // The module passes can move suppliers after the initial class sort.
        // Start with that adverse order to pin the final scheduling boundary.
        changes.changes.sort_by_key(|p| {
            matches!(
                p.change,
                Change::Module(ModuleChange::CreateModule { .. })
                    | Change::Permission(GrantChange::PublicExecution { .. })
            )
        });
        let result = scheduled(
            pbps_diff::order::propose(changes),
            &schema,
            &ids,
            &Facts::default(),
        )
        .unwrap()
        .changes;
        let policy = result
            .changes
            .iter()
            .position(|p| matches!(p.change, Change::Policy(PolicyChange::CreatePolicy { .. })))
            .unwrap();
        let flags = result
            .changes
            .iter()
            .position(|p| {
                matches!(
                    p.change,
                    Change::Policy(PolicyChange::SetRowSecurity { .. })
                )
            })
            .unwrap();
        for (at, step) in result.changes.iter().enumerate() {
            if matches!(
                step.change,
                Change::Module(ModuleChange::CreateModule { .. })
                    | Change::Permission(GrantChange::PublicExecution { .. })
            ) {
                assert!(at < policy);
            }
        }
        assert!(policy < flags);
        let again = scheduled(result.clone(), &schema, &ids, &Facts::default()).unwrap();
        assert_eq!(again.changes, result);
    }

    // A test rendering: what each change is, in the plan's order.
    #[allow(clippy::wildcard_enum_match_arm)]
    fn names(cs: &ChangeSet) -> Vec<String> {
        cs.changes
            .iter()
            .map(|p| match &p.change {
                Change::Table(TableChange::CreateTable { name, .. }) => {
                    format!("table {name}", name = name.shown())
                }
                Change::Module(ModuleChange::CreateModule { id, .. }) => {
                    format!("create {id}", id = id.shown())
                }
                Change::Module(ModuleChange::DropModule { id, .. }) => {
                    format!("drop {id}", id = id.shown())
                }
                Change::Column(ColumnChange::AlterColumnDefault { column, .. }) => {
                    format!("default {}.{}", column.table.shown(), column.name.shown())
                }
                Change::Role(RoleChange::DropRole { name, .. }) => format!(
                    "drop role {name}",
                    // Preserve the original spelling in this SQL or comparison fixture.
                    name = name.raw(),
                ),
                other => format!("{other:?}"),
            })
            .collect()
    }

    fn position(order: &[String], what: &str) -> usize {
        order
            .iter()
            .position(|n| n == what)
            .unwrap_or_else(|| panic!("{what} is not in {order:?}"))
    }

    #[test]
    fn a_deferred_key_keeps_its_dependents_without_carrying_unrelated_foreign_keys() {
        use pbps_model::{
            CheckConstraint, ForeignKey, PrimaryKey, ReplicaIdentity, UniqueConstraint,
        };

        for drop_trigger in [false, true] {
            for kind in ["unique", "primary", "check"] {
                let mut before = Schema::default();
                let mut ids = IdsFile::default();
                let t = TableName::new("app", "t");
                let c = TableName::new("app", "c");
                let r = TableName::new("app", "r");
                for table in [&t, &c, &r] {
                    let mut shape = Table::default();
                    let mut id = column(ValueSource::None);
                    id.nullable = false;
                    shape.columns.insert("id".into(), id);
                    before.tables.insert(table.clone(), shape);
                    ids.tables.insert(
                        Uid::derived(UidKind::Table, &table.shown().to_string(), 0),
                        table.clone(),
                    );
                    ids.columns.insert(
                        Uid::derived(UidKind::Column, &format!("{}.id", table.shown()), 0),
                        table.column("id"),
                    );
                }
                let key = |name: &str| PrimaryKey {
                    name: Some(name.into()),
                    columns: vec!["id".into()],
                    storage_parameters: BTreeMap::new(),
                    filegroup: None,
                };
                before.tables.get_mut(&r).unwrap().primary_key = Some(key("pk_r"));
                let trigger = ModuleId::Trigger {
                    on: t.clone(),
                    name: "audit".into(),
                };
                before.modules.insert(
                    id("app.f()"),
                    function("() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RETURN NEW; END $$"),
                );
                before.modules.insert(
                    trigger.clone(),
                    Module {
                        kind: ModuleKind::Trigger,
                        description: None,
                        definition:
                            "CONSTRAINT AFTER INSERT ON app.t FOR EACH ROW EXECUTE FUNCTION app.f()"
                                .into(),
                        options: Default::default(),
                    },
                );
                let mut after = before.clone();
                if drop_trigger {
                    after.modules.remove(&trigger);
                } else {
                    after.modules.get_mut(&trigger).unwrap().definition =
                        "AFTER INSERT ON app.t FOR EACH ROW EXECUTE FUNCTION app.f()".into();
                }
                let target = after.tables.get_mut(&t).unwrap();
                match kind {
                    "unique" => {
                        target.unique.insert(
                            "audit".into(),
                            UniqueConstraint {
                                columns: vec!["id".into()],
                                storage_parameters: BTreeMap::new(),
                                filegroup: None,
                            },
                        );
                        target.replica_identity = Some(ReplicaIdentity::Unique("audit".into()));
                    }
                    "primary" => {
                        target.primary_key = Some(key("audit"));
                        target.replica_identity = Some(ReplicaIdentity::PrimaryKey);
                    }
                    _ => {
                        target.checks.insert(
                            "audit".into(),
                            CheckConstraint {
                                expression: "id >= 0".into(),
                            },
                        );
                    }
                }
                let fk = |target| ForeignKey {
                    columns: vec!["id".into()],
                    references_table: target,
                    references_columns: vec!["id".into()],
                    on_delete: Default::default(),
                    on_update: Default::default(),
                };
                let child = after.tables.get_mut(&c).unwrap();
                child.foreign_keys.insert(
                    "dependent".into(),
                    fk(if kind == "check" {
                        r.clone()
                    } else {
                        t.clone()
                    }),
                );
                child.foreign_keys.insert("unrelated".into(), fk(r.clone()));
                let base = pbps_diff::Side {
                    schema: &before,
                    ids: &ids,
                };
                let desired = pbps_diff::Side {
                    schema: &after,
                    ids: &ids,
                };
                let raw = pbps_diff::diff(base, desired, &pg(), &Default::default()).unwrap();
                let result = schedule(
                    raw.clone(),
                    &Declarations {
                        schema: &after,
                        sources: Sources {
                            before: base,
                            after: &ids,
                        },
                        annotations: &Default::default(),
                    },
                    &Facts::default(),
                    &pg(),
                )
                .unwrap();
                let changes = &result.changes.changes;
                let at = |predicate: &dyn Fn(&Change) -> bool| {
                    changes.iter().position(|p| predicate(&p.change)).unwrap()
                };
                let release = at(&|change| {
                    matches!(
                        change,
                        Change::Module(ModuleChange::AlterModule { .. })
                            | Change::Module(ModuleChange::DropModule { .. })
                    )
                });
                let claim = at(&|change| {
                    matches!(
                        change,
                        Change::Constraint(ConstraintChange::AddUnique { .. })
                            | Change::Constraint(ConstraintChange::SetPrimaryKey { .. })
                            | Change::Constraint(ConstraintChange::AddCheck { .. })
                    )
                });
                let dependent = at(
                    &|change| matches!(change, Change::Constraint(ConstraintChange::AddForeignKey { name, .. }) if name.raw() == "dependent"),
                );
                let unrelated = at(
                    &|change| matches!(change, Change::Constraint(ConstraintChange::AddForeignKey { name, .. }) if name.raw() == "unrelated"),
                );
                assert!(release < claim, "{kind}, drop={drop_trigger}: {changes:?}");
                if kind != "check" {
                    let identity = at(&|change| {
                        matches!(
                            change,
                            Change::TableProperty(TablePropertyChange::SetReplicaIdentity { .. })
                        )
                    });
                    assert!(claim < identity, "{kind}: {changes:?}");
                }
                if drop_trigger {
                    // A drop already precedes the additions; importing its
                    // dependents must not perturb that satisfied handover.
                    assert_eq!(result.changes, raw);
                } else {
                    assert!(unrelated < release, "{kind}: {changes:?}");
                    assert_eq!(claim < dependent, kind != "check", "{kind}: {changes:?}");
                }
            }
        }
    }

    /// #1598: the differ puts a table (class 7) ahead of every function
    /// (class 14), so with no pass behind it a table calling a function is
    /// created first. Offline the schedule runs the passes that read no
    /// catalog, and what calls a function follows it.
    #[test]
    fn offline_generated_table_names_precede_functions_and_its_columns_follow_them() {
        let (schema, ids) = declarations();
        let differ = differ_order(&schema, &ids);
        let order = names(&differ);
        assert!(
            position(&order, "table app.gen") < position(&order, "create app.zz_double(integer)")
        );

        let offline = scheduled(differ.clone(), &schema, &ids, &Facts::default()).unwrap();
        let order = names(&offline.changes);
        // Names exist before the function; only the generation waits.
        let function = position(&order, "create app.zz_double(integer)");
        assert!(position(&order, "table app.gen") < function);
        assert!(
            offline
                .changes
                .changes
                .iter()
                .enumerate()
                .any(|(i, p)| i > function
                    && matches!(&p.change, Change::Column(ColumnChange::AddColumn { table, name, .. })
                if table.name == "gen" && name.raw() == "g"))
        );
        // A default is split out of its table and set after the function.
        assert!(position(&order, "table app.dflt") < position(&order, "create app.zz()"));
        assert!(position(&order, "create app.zz()") < position(&order, "default app.dflt.note"));
        // Negative: tables that stay in place keep the differ's order among
        // themselves, and a table that calls nothing stays ahead of the
        // function.
        let before = names(&differ);
        assert_eq!(
            position(&before, "table app.a_plain") < position(&before, "table app.dflt"),
            position(&order, "table app.a_plain") < position(&order, "table app.dflt"),
        );
        assert!(position(&order, "table app.a_plain") < position(&order, "create app.zz()"));
        assert_eq!(offline.split, 2);
        assert_eq!(offline.skipped, []);
    }

    /// The offline order is the catalog-free order of `plan --db`: the same
    /// declarations with a catalog that held no dependents are given the same
    /// plan, so the preview shows what `plan --db` would do when it has
    /// nothing to add.
    #[test]
    fn the_offline_order_equals_the_order_of_a_catalog_that_found_nothing() {
        let (schema, ids) = declarations();
        let differ = differ_order(&schema, &ids);
        let found = ModuleDependents::new();
        let offline = scheduled(differ.clone(), &schema, &ids, &Facts::default()).unwrap();
        let connected = scheduled(
            differ,
            &schema,
            &ids,
            &Facts::default().with_module_dependents(&found),
        )
        .unwrap();
        assert_eq!(offline.changes, connected.changes);
        assert_eq!(
            (offline.added, offline.split, offline.moved),
            (connected.added, connected.split, connected.moved)
        );
    }

    /// The passes as the call sites ran them before the schedule held the list
    /// (#1955): bootstrap's three, and `plan --db`'s all of them over a
    /// catalog that found nothing. Kept as the reference the schedule must
    /// reproduce, so that moving the list changed which call sites order a
    /// plan and not how a plan is ordered.
    mod before_the_schedule {
        use super::*;
        use pbps_diff::order::deployment::{
            after_their_parents_defaults, before_its_partitions_indexes, split_new_tables,
        };
        use pbps_diff::order::{settle_public_execution, take_public_execution};

        fn split_moving_defaults(cs: &mut PlanningPlan, schema: &Schema, dialect: &dyn Dialect) {
            let functions = crate::dependents::test_adapters::function_creates(cs.changes());
            pbps_diff::order::split_moving_defaults(cs, schema, dialect, &functions);
        }

        fn after_the_rebuilds(
            cs: &mut PlanningPlan,
            released: &BTreeSet<super::ColumnRef>,
            deps: &ModuleDeps,
            schema: &Schema,
            dialect: &dyn crate::certified_fixture::FixtureEmission,
        ) -> Result<usize, String> {
            let order = pbps_diff::order::Schedule::new(cs.changes.len());
            pbps_diff::order::deployment::after_the_rebuilds(
                cs, released, deps, schema, order, dialect,
            )
        }

        pub(super) fn bootstrap(mut cs: PlanningPlan, schema: &Schema, ids: &IdsFile) -> ChangeSet {
            let decisions = take_public_execution(&mut cs);
            split_new_tables(&mut cs, &[ids], &ModuleDeps::new(), &pg()).unwrap();
            after_the_rebuilds(&mut cs, &BTreeSet::new(), &ModuleDeps::new(), schema, &pg())
                .unwrap();
            after_their_parents_defaults(&mut cs, schema, &[ids], &pg()).unwrap();
            settle_public_execution(&mut cs, decisions);
            cs.changes().clone()
        }

        pub(super) fn connected(mut cs: PlanningPlan, schema: &Schema, ids: &IdsFile) -> ChangeSet {
            let decisions = take_public_execution(&mut cs);
            let both = [ids, &IdsFile::default()];
            split_new_tables(&mut cs, &both, &ModuleDeps::new(), &pg()).unwrap();
            split_moving_defaults(&mut cs, schema, &pg());
            after_the_rebuilds(&mut cs, &BTreeSet::new(), &ModuleDeps::new(), schema, &pg())
                .unwrap();
            after_their_parents_defaults(&mut cs, schema, &both, &pg()).unwrap();
            before_its_partitions_indexes(&mut cs, schema, &pg()).unwrap();
            settle_public_execution(&mut cs, decisions);
            cs.changes().clone()
        }
    }

    /// Bootstrap and `plan --db` order a plan from the same declarations as
    /// they did before the schedule held the passes. Bootstrap now also runs
    /// the two passes it never ran, which act only on a create beside a
    /// standing DEFAULT partition and on a parent's index built after a
    /// partition's own; these declarations have neither.
    #[test]
    fn the_schedule_orders_as_bootstrap_and_plan_db_did() {
        let (schema, ids) = declarations();
        let differ = differ_order(&schema, &ids);
        let moved = before_the_schedule::bootstrap(
            pbps_diff::order::propose(differ.changes().clone()),
            &schema,
            &ids,
        );
        assert_ne!(moved, differ, "the reference moves something");
        let now = scheduled(differ.clone(), &schema, &ids, &Facts::default()).unwrap();
        assert_eq!(now.changes, moved);
        let nothing = ModuleDependents::new();
        let connected = scheduled(
            differ.clone(),
            &schema,
            &ids,
            &Facts::default().with_module_dependents(&nothing),
        )
        .unwrap();
        assert_eq!(
            connected.changes,
            before_the_schedule::connected(
                pbps_diff::order::propose(differ.changes().clone()),
                &schema,
                &ids
            )
        );
    }

    /// The schedule is stable: an order it made is not changed by making it
    /// again, so a caller that schedules twice (a re-plan) cannot move a
    /// change the first time left in place.
    #[test]
    fn scheduling_a_scheduled_plan_changes_nothing() {
        let (schema, ids) = declarations();
        let once = scheduled(
            differ_order(&schema, &ids),
            &schema,
            &ids,
            &Facts::default(),
        )
        .unwrap()
        .changes;
        let twice = scheduled(once.clone(), &schema, &ids, &Facts::default()).unwrap();
        assert_eq!(once, twice.changes);
    }

    /// A pass that needs the catalog's answer is skipped offline and named,
    /// not run over an empty read. The same plan with a catalog that found a
    /// dependent the declarations do not manage is refused by `weave`; with
    /// nothing found, it passes; with nothing asked, it is skipped. Three
    /// outcomes for three states of the fact, none of them the other's.
    #[test]
    fn a_pass_that_needs_a_catalog_fact_is_skipped_offline_and_never_run_over_an_empty_read() {
        let schema = Schema::default();
        let ids = IdsFile::default();
        let plan = || ChangeSet {
            changes: vec![PlannedChange::new(Change::Module(
                ModuleChange::DropModule {
                    id: id("app.f(integer)"),
                    kind: ModuleKind::Function,
                },
            ))],
        };
        let stranger = ModuleDependents::from([(
            id("app.f(integer)"),
            vec![Dependent {
                described: "view app.v".into(),
                holds: Holds::Module(id("app.v")),
            }],
        )]);
        let nothing = ModuleDependents::from([(id("app.f(integer)"), Vec::new())]);

        let offline = scheduled(
            pbps_diff::order::propose(plan()),
            &schema,
            &ids,
            &Facts::default(),
        )
        .unwrap();
        assert_eq!(offline.skipped, [Skipped::Weave]);
        assert_eq!(offline.changes, plan());

        let empty = scheduled(
            pbps_diff::order::propose(plan()),
            &schema,
            &ids,
            &Facts::default().with_module_dependents(&nothing),
        )
        .unwrap();
        assert_eq!(empty.skipped, []);

        let refused = scheduled(
            pbps_diff::order::propose(plan()),
            &schema,
            &ids,
            &Facts::default().with_module_dependents(&stranger),
        )
        .unwrap_err();
        assert!(
            refused
                .to_string()
                .starts_with("module_dependents (PostgreSQL): "),
            "{refused}"
        );
        assert!(refused.to_string().contains("app.v"), "{refused}");
    }

    /// A plan that drops or rebuilds no module has nothing for `weave` to
    /// place, so nothing is skipped and nothing is reported.
    #[test]
    fn a_plan_with_no_module_drop_skips_nothing_offline() {
        let (schema, ids) = declarations();
        let offline = scheduled(
            differ_order(&schema, &ids),
            &schema,
            &ids,
            &Facts::default(),
        )
        .unwrap();
        assert_eq!(offline.skipped, []);
    }

    /// A role drop's order depends on who holds whom, which only the catalog
    /// says. Offline the pass is skipped and named, and the drops keep the
    /// differ's order; with the members read it runs, writes them into the
    /// drops and orders the holder first.
    #[test]
    fn role_drops_are_ordered_by_membership_only_once_the_members_are_read() {
        let schema = Schema::default();
        let ids = IdsFile::default();
        let drop = |name: &str| {
            PlannedChange::new(Change::Role(RoleChange::DropRole {
                // Effect analysis reads the identity history too: distinct
                // roles cannot share one synthetic identity.
                uid: Uid::derived(UidKind::Role, name, 0),
                name: name.to_owned().into(),
                members: Vec::new(),
            }))
        };
        let plan = || ChangeSet {
            changes: vec![drop("member"), drop("holder")],
        };
        let sql_server = pbps_mssql::Mssql;
        let run = |facts: &Facts<'_>| {
            schedule(
                pbps_diff::order::propose(plan()),
                &Declarations {
                    schema: &schema,
                    sources: Sources {
                        before: pbps_diff::Side {
                            schema: &schema,
                            ids: &ids,
                        },
                        after: &ids,
                    },
                    annotations: &Default::default(),
                },
                facts,
                &sql_server,
            )
            .unwrap()
        };

        let offline = run(&Facts::default());
        assert_eq!(offline.skipped, [Skipped::RoleDrops]);
        assert_eq!(
            names(&offline.changes),
            ["drop role member", "drop role holder"]
        );

        let members = RoleMembers::from([("holder".into(), vec!["member".into()])]);
        let connected = run(&Facts::default().with_role_members(&members));
        assert_eq!(connected.skipped, []);
        assert_eq!(
            names(&connected.changes),
            ["drop role holder", "drop role member"]
        );
        // The members are written into the plan by name (ADR-0005).
        assert!(connected.changes.changes.iter().any(|p| matches!(
            &p.change,
            Change::Role(RoleChange::DropRole { name, members, .. }) if name.raw() == "holder" && members == &[pbps_model::RoleName::from("member")]
        )));

        // Read and empty: a role the read does not name holds nobody.
        let none = RoleMembers::new();
        let nobody = run(&Facts::default().with_role_members(&none));
        assert_eq!(nobody.skipped, []);
        assert_eq!(
            names(&nobody.changes),
            ["drop role member", "drop role holder"]
        );
        assert_eq!(offline.changes, plan());
        assert_eq!(nobody.changes, plan());

        // Unread also preserves any membership payload already supplied;
        // treating it as an empty read would silently erase that payload.
        let mut supplied = plan();
        if let Change::Role(RoleChange::DropRole { members, .. }) = &mut supplied.changes[1].change
        {
            members.push("member".into());
        }
        let unread = schedule(
            pbps_diff::order::propose(supplied.clone()),
            &Declarations {
                schema: &schema,
                sources: Sources {
                    before: pbps_diff::Side {
                        schema: &schema,
                        ids: &ids,
                    },
                    after: &ids,
                },
                annotations: &Default::default(),
            },
            &Facts::default(),
            &sql_server,
        )
        .unwrap();
        assert_eq!(unread.changes, supplied);
        assert_eq!(unread.skipped, [Skipped::RoleDrops]);
    }

    /// The passes that reorder a PostgreSQL plan are not SQL Server's: a plan
    /// for it comes back as it went in, whatever it holds.
    #[test]
    fn a_sql_server_plan_gets_no_postgresql_pass() {
        let (schema, ids) = declarations();
        let differ = differ_order(&schema, &ids);
        let sql_server = pbps_mssql::Mssql;
        let out = schedule(
            differ.clone(),
            &Declarations {
                schema: &schema,
                sources: Sources {
                    before: pbps_diff::Side {
                        schema: &Schema::default(),
                        ids: &IdsFile::default(),
                    },
                    after: &ids,
                },
                annotations: &Default::default(),
            },
            &Facts::default(),
            &sql_server,
        )
        .unwrap();
        assert_eq!(out.changes, differ);
        assert_eq!(out.skipped, []);
    }
}
