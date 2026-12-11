#![forbid(clippy::wildcard_enum_match_arm)]
//! What each change's statements spend on PostgreSQL, beside the emitter that
//! writes them (DEC-3443.2). `forbid`, unlike the workspace's `warn`, cannot
//! be lowered by a local `#[allow]`. A read inside a statement is stated in
//! its change's arm; a pre-flight probe's is not, since `doctor --plan`
//! explains apply's own probes (DEC-3443.1). `USAGE` on each named schema
//! (decision 294) is added at the end.

use std::collections::BTreeSet;

use pbps_db::doctor::{Demand, Demands, Right, Securable};
use pbps_model::{
    Change, ColumnChange, ColumnType, CommentTarget, ConstraintChange, ExtensionChange,
    GrantChange, GrantTarget, IndexChange, ModuleChange, ModuleId, ObjectName, PartitionChange,
    Permission, PolicyChange, RoleChange, RowChange, SearchChange, TableChange,
    TablePropertyChange, TypeChange, TypeRef, TypeValueChange,
};

/// What `change` spends, and what it creates and renames.
pub(crate) fn demands(change: &Change) -> Demands {
    let mut d = Spend(Demands::default());
    match change {
        Change::Table(table) => match table {
            TableChange::CreateTable {
                name,
                table,
                beside_default,
                moves_at_most,
                ..
            } => {
                d.create_in(&name.schema);
                // A partition is attached to its parent by its creation.
                if let Some(of) = &table.partition_of {
                    d.own(&of.parent);
                }
                table.columns.values().for_each(|c| d.uses(&c.ty));
                // The move out of a DEFAULT (emit.rs `beside_its_default`):
                // the new table is made `LIKE` its parent, the DEFAULT's rows
                // of its range are counted `FOR UPDATE` and moved with
                // `DELETE ... RETURNING` into it. Allowed to move a row, it
                // first reads what references the rows it moves.
                // The `SHARE` lock is met by the `DELETE`; the row lock by
                // `UPDATE` on any one column (measured).
                if let (Some(default), Some(of)) = (beside_default, &table.partition_of) {
                    d.privilege("SELECT", rel(&of.parent));
                    d.privilege("SELECT", rel(default));
                    d.privilege("UPDATE", Securable::AnyColumn(default.clone()));
                    d.privilege("DELETE", rel(default));
                    d.privilege("INSERT", rel(name));
                    if moves_at_most.is_some_and(|n| n > 0) {
                        let referrers = Securable::Referrers(default.clone(), Default::default());
                        d.privilege("SELECT", referrers);
                    }
                }
                d.0.creates.push(rel(name));
            }
            TableChange::DropTable {
                name, detach_from, ..
            } => {
                detach_from.iter().for_each(|parent| d.own(parent));
                d.need(Right::Drop, rel(name));
            }
            TableChange::RenameTable { from, to, .. } => {
                d.own(from);
                d.moved(&from.schema, &to.schema);
                d.rename(rel(from), rel(to));
            }
            // SQLite's; this emitter refuses it, so nothing runs.
            TableChange::RebuildTable { .. } => {}
        },
        Change::TableProperty(property) => match property {
            TablePropertyChange::SetReplicaIdentity { table, .. }
            | TablePropertyChange::SetStorageParameters { table, .. }
            | TablePropertyChange::SetTablePersistence { table, .. } => d.own(table),
            TablePropertyChange::SetComment { target, .. } => match target {
                CommentTarget::Table { table, .. }
                | CommentTarget::Index { table, .. }
                | CommentTarget::Constraint { table, .. } => d.own(table),
                CommentTarget::Column { column, .. } => d.own(&column.table),
                CommentTarget::Type { name, .. }
                | CommentTarget::DomainConstraint { domain: name, .. } => {
                    d.need(Right::Ownership, ty(name));
                }
            },
        },
        Change::Partition(partition) => match partition {
            // Refused by this emitter: a rebuild runs as its parts below.
            PartitionChange::RebuildPartitionedTable(_) => {}
            // The copy's recipe, as `copy_table_rows` writes it: each source
            // column it reads, into each target column it lists. A stage's
            // expression sees its own input only.
            PartitionChange::CopyTableRows(copy) => {
                let (mut read, mut written) = (BTreeSet::new(), BTreeSet::new());
                for column in &copy.columns {
                    read.extend(column.source.iter().map(|s| s.column.name.clone()));
                    written.insert(column.target.name.clone());
                }
                d.privilege("SELECT", columns_or_any(&copy.source.name, read));
                d.privilege("INSERT", columns_or_any(&copy.target.name, written));
            }
            // Without the right the engine warns and skips the table, and the
            // apply goes on: advice, not a gap.
            PartitionChange::AnalyzeTableTree(tree) => d.0.needs.push(Demand {
                advised: true,
                ..Demand::new(Right::Ownership, rel(&tree.parent.name))
            }),
            PartitionChange::DetachPartition {
                table,
                parent,
                names,
                ..
            } => {
                d.own(parent);
                d.own(table);
                if crate::emit::detach_renames(names) {
                    d.privilege(LOCKS, rel(parent));
                }
            }
            PartitionChange::AttachPartition { table, parent, .. } => {
                d.own(parent);
                d.own(table);
            }
            PartitionChange::SetPartitionNotNull { table, .. } => d.own(table),
            PartitionChange::SetPartitionDefault { table, .. } => d.own(table),
        },
        Change::Column(column) => match column {
            ColumnChange::AddColumn {
                table,
                name,
                column,
                ..
            } => {
                d.own(table);
                d.uses(&column.ty);
                d.numbered(&table.column(name.clone()), &column.value_source);
            }
            ColumnChange::RenameColumn {
                table, from, to, ..
            } => {
                d.own(table);
                let columns = |c: &pbps_model::ColumnName| {
                    Securable::Columns(table.clone(), [c.clone()].into())
                };
                d.rename(columns(from), columns(to));
            }
            ColumnChange::AlterColumnType { column, to, .. } => {
                d.own(&column.table);
                d.uses(to);
            }
            ColumnChange::AlterColumnNullability { column, .. }
            | ColumnChange::DropColumn { column, .. }
            | ColumnChange::AlterColumnDefault { column, .. }
            | ColumnChange::AlterColumnExpression { column, .. } => d.own(&column.table),
            // A source put on continues past the column's values, which the
            // block reads (emit.rs `numbering`); one retuned in place does
            // neither. One converted from another that counts the same way
            // continues past the old counter, which the block reads too.
            ColumnChange::AlterColumnNumbering {
                column, from, to, ..
            } => {
                d.own(&column.table);
                if crate::emit::numbering_locks(from, to) {
                    d.privilege(LOCKS, rel(&column.table));
                }
                if pbps_model::NumberingKind::installed(from, to) {
                    d.numbered(column, to);
                    let read = [column.name.clone()].into();
                    d.privilege("SELECT", Securable::Columns(column.table.clone(), read));
                    if crate::emit::continues_counter(from, to) {
                        let old = pbps_model::GrantTarget::Sequence(column.clone());
                        d.privilege("SELECT", Securable::Grant(old));
                    }
                }
            }
            // SQL Server's, refused here; and a deprecation is no statement.
            ColumnChange::AddComputedColumn { .. }
            | ColumnChange::DropComputedColumn { .. }
            | ColumnChange::SetColumnDeprecated { .. } => {}
        },
        Change::Constraint(constraint) => match constraint {
            ConstraintChange::SetPrimaryKey { table, to, .. } => d.keyed(table, to.is_some()),
            ConstraintChange::SetExclusion { table, to, .. } => d.keyed(table, to.is_some()),
            ConstraintChange::AddUnique { table, .. } => d.keyed(table, true),
            ConstraintChange::AddCheck { table, .. } => d.own(table),
            ConstraintChange::AddForeignKey {
                table, constraint, ..
            } => {
                d.own(table);
                // Authorized on the referenced side, per column (#215,
                // decision 440).
                let parent = Securable::Columns(
                    constraint.references_table.clone(),
                    constraint.references_columns.iter().cloned().collect(),
                );
                d.privilege("REFERENCES", parent);
            }
            ConstraintChange::DropForeignKey { table, name } => {
                d.own(table);
                d.0.drops_keys.push((table.clone(), name.raw().to_owned()));
            }
            ConstraintChange::DropUnique { table, .. }
            | ConstraintChange::DropCheck { table, .. } => d.own(table),
        },
        Change::Index(index) => match index {
            IndexChange::BuildPartitionedIndex(build) => {
                d.indexed(&build.parent.name);
                build.clones.iter().for_each(|c| d.indexed(&c.leaf.name));
            }
            // An index's owner is its table's: there is no other to ask.
            IndexChange::SetIndexStorageParameters { table, .. } => d.own(table),
            IndexChange::AddIndex { table, .. } => d.indexed(table),
            IndexChange::DropIndex { table, .. } => d.need(Right::Drop, rel(table)),
        },
        Change::Policy(policy) => match policy {
            PolicyChange::CreatePolicy { table, .. }
            | PolicyChange::DropPolicy { table, .. }
            | PolicyChange::SetRowSecurity { table, .. } => d.own(table),
        },
        Change::Row(row) => match row {
            RowChange::InsertRow {
                table,
                key_column,
                row,
                ..
            } => {
                let columns = std::iter::once(key_column.clone())
                    .chain(row.columns().map(|(c, _)| c.clone()))
                    .collect();
                d.privilege("INSERT", Securable::Columns(table.clone(), columns));
                d.key(table, key_column);
            }
            RowChange::UpdateRow {
                table,
                key_column,
                columns,
                ..
            } => {
                let set = columns.keys().cloned().collect();
                d.privilege("UPDATE", Securable::Columns(table.clone(), set));
                d.key(table, key_column);
            }
            // Its in-statement guard reads every table whose key references
            // this one, as the apply login, through the catalog: the plan
            // does not name them.
            RowChange::DeleteRow {
                table, key_column, ..
            } => {
                d.privilege("DELETE", rel(table));
                // The guard locks the row `FOR UPDATE` first: `UPDATE` on
                // any one column (measured, DEC-3443.2).
                d.privilege("UPDATE", Securable::AnyColumn(table.clone()));
                d.key(table, key_column);
                d.privilege(
                    "SELECT",
                    Securable::Referrers(table.clone(), Default::default()),
                );
            }
            // No statement: what the plan records, not what it runs.
            RowChange::SetDataMode { .. } | RowChange::SetEnsureKeys { .. } => {}
        },
        Change::Module(module) => match module {
            ModuleChange::CreateModule { id, .. } => d.create_module(id),
            ModuleChange::AlterModule { id, .. } => {
                d.drop_module(id);
                d.create_module(id);
            }
            ModuleChange::DropModule { id, .. } => d.drop_module(id),
        },
        Change::Permission(permission) => match permission {
            GrantChange::Grant {
                target,
                permissions,
                ..
            } => {
                for p in permissions {
                    d.need(Right::GrantOption(*p), Securable::Grant(target.clone()));
                }
            }
            GrantChange::Revoke {
                role,
                target,
                permissions,
            } => {
                for p in permissions {
                    d.need(Right::GrantOption(*p), Securable::Grant(target.clone()));
                    d.need(
                        Right::Revoke(role.clone(), *p),
                        Securable::Grant(target.clone()),
                    );
                }
            }
            // Met when the plan creates the routine, which it always does
            // (DECISIONS 517).
            GrantChange::PublicExecution { routine, .. } => d.need(
                Right::GrantOption(Permission::Execute),
                Securable::Grant(pbps_model::GrantTarget::Routine(routine.clone())),
            ),
        },
        Change::TypeValue(value) => match value {
            TypeValueChange::AddEnumValue { name, .. }
            | TypeValueChange::RenameEnumValue { name, .. }
            | TypeValueChange::AlterDomain { name, .. } => d.need(Right::Ownership, ty(name)),
            TypeValueChange::EnumRebuild {
                name, tmp, step, ..
            } => match step {
                pbps_model::EnumRebuildStep::Create { .. } => {
                    d.create_in(tmp.schema());
                    d.0.creates.push(ty(tmp));
                }
                pbps_model::EnumRebuildStep::Retype { column, .. } => {
                    d.own(&column.table);
                    d.privilege("USAGE", ty(tmp));
                }
                pbps_model::EnumRebuildStep::Swap { .. } => {
                    d.need(Right::Drop, ty(name));
                    d.need(Right::Ownership, ty(tmp));
                    d.rename(ty(tmp), ty(name));
                }
            },
        },
        // Refused by this emitter as by-hand steps (ADR-0010 §3): nothing runs.
        Change::Role(role) => match role {
            RoleChange::CreateRole { .. }
            | RoleChange::DropRole { .. }
            | RoleChange::RenameRole { .. } => {}
        },
        Change::Type(r#type) => match r#type {
            TypeChange::CreateType {
                name, definition, ..
            } => {
                d.create_in(name.schema());
                if let pbps_model::ManagedType::Domain { base, .. } = definition.as_ref() {
                    d.uses(base);
                }
                d.0.creates.push(ty(name));
            }
            TypeChange::DropType { name, .. } => d.need(Right::Drop, ty(name)),
            TypeChange::RenameType { from, to, .. } => {
                d.need(Right::Ownership, ty(from));
                d.moved(from.schema(), to.schema());
                d.rename(ty(from), ty(to));
            }
        },
        Change::Extension(extension) => match extension {
            // No `CREATE` on its schema: a trusted script runs as the
            // bootstrap superuser, an untrusted one needs a superuser anyway.
            ExtensionChange::CreateExtension {
                name, definition, ..
            } => {
                let on = Securable::Extension(name.raw().to_owned());
                d.need(Right::Install(definition.version.clone()), on.clone());
                d.0.creates.push(on);
            }
            ExtensionChange::DropExtension { name, .. } => {
                d.need(
                    Right::Ownership,
                    Securable::Extension(name.raw().to_owned()),
                );
            }
            // Its owner, and the target version's script under the install
            // rule (extension_provider.rs `script_privilege`).
            ExtensionChange::UpdateExtension { name, to, .. } => {
                let on = Securable::Extension(name.raw().to_owned());
                d.need(Right::Ownership, on.clone());
                d.need(Right::Install(to.version.clone()), on);
            }
            ExtensionChange::SetExtensionSchema { name, to, .. } => {
                d.need(
                    Right::Ownership,
                    Securable::Extension(name.raw().to_owned()),
                );
                d.create_in(&to.schema);
            }
        },
        Change::Search(search) => match search {
            SearchChange::CreateSearch { name, .. } => {
                d.create_in(name.name.schema());
                d.0.creates.push(search_object(name));
            }
            SearchChange::DropSearch { name, .. } => d.need(Right::Drop, search_object(name)),
            SearchChange::AlterSearchMapping { name, .. }
            | SearchChange::AlterSearchDictionary { name, .. } => {
                d.need(Right::Ownership, search_object(name));
            }
            SearchChange::RenameSearch { from, to, .. } => {
                d.need(Right::Ownership, search_object(from));
                d.moved(from.name.schema(), to.name.schema());
                d.rename(search_object(from), search_object(to));
            }
        },
    }
    d.with_schema_usage()
}

fn rel(name: &ObjectName) -> Securable {
    Securable::Relation(name.clone())
}

fn ty(name: &TypeRef) -> Securable {
    Securable::Type(ObjectName::new(name.schema(), name.name()))
}

fn search_object(name: &pbps_model::SearchRef) -> Securable {
    Securable::Search(
        name.kind,
        ObjectName::new(name.name.schema(), name.name.name()),
    )
}

/// The demands of one change as its arm builds them.
struct Spend(Demands);

impl Spend {
    fn need(&mut self, right: Right, on: Securable) {
        self.0.needs.push(Demand::new(right, on));
    }

    fn privilege(&mut self, word: &'static str, on: Securable) {
        self.need(Right::Privilege(word), on);
    }

    fn own(&mut self, table: &ObjectName) {
        self.need(Right::Ownership, rel(table));
    }

    fn create_in(&mut self, schema: &str) {
        self.privilege("CREATE", Securable::Schema(schema.to_owned()));
    }

    /// A move to another schema needs `CREATE` there.
    fn moved(&mut self, from: &str, to: &str) {
        if from != to {
            self.create_in(to);
        }
    }

    /// A numbering source put on a column creates its sequence, an
    /// identity's too, in the table's schema (measured: `CREATE` there). A
    /// later grant on that column's sequence is then met by the creation.
    fn numbered(&mut self, column: &pbps_model::ColumnRef, source: &pbps_model::ValueSource) {
        if pbps_model::NumberingKind::of(source).is_some() {
            self.create_in(&column.table.schema);
            let sequence = pbps_model::GrantTarget::Sequence(column.clone());
            self.0.creates.push(Securable::Grant(sequence));
        }
    }

    /// A new index goes into its table's schema, and `DefineIndex` checks
    /// `CREATE` there again even for the table's owner; a retype's rebuild of
    /// existing indexes does not.
    fn indexed(&mut self, table: &ObjectName) {
        self.own(table);
        self.create_in(&table.schema);
    }

    /// A key constraint: indexed when one is added.
    fn keyed(&mut self, table: &ObjectName, added: bool) {
        self.own(table);
        if added {
            self.create_in(&table.schema);
        }
    }

    /// A row statement finds its row by the key column.
    fn key(&mut self, table: &ObjectName, key: &pbps_model::ColumnName) {
        self.privilege(
            "SELECT",
            Securable::Columns(table.clone(), [key.clone()].into()),
        );
    }

    /// `USAGE` on a declared type a column or domain is built on.
    fn uses(&mut self, column: &ColumnType) {
        if let Some(user) = column.type_ref() {
            self.privilege("USAGE", ty(user));
        }
    }

    fn rename(&mut self, from: Securable, to: Securable) {
        self.0.renames.push((from, to));
    }

    fn create_module(&mut self, id: &ModuleId) {
        match id {
            // `TRIGGER` on its table, which ownership also gives. The function
            // it runs is named only inside the definition, which this tool
            // does not parse (ADR-0009 §1).
            ModuleId::Trigger { on, .. } => self.privilege("TRIGGER", rel(on)),
            ModuleId::Routine(routine) => {
                self.create_in(&routine.name.schema);
                self.0.creates.push(Securable::Routine(routine.clone()));
            }
            ModuleId::Named(view) => {
                self.create_in(&view.schema);
                self.0.creates.push(rel(view));
            }
        }
    }

    fn drop_module(&mut self, id: &ModuleId) {
        match id {
            // `DROP TRIGGER ... ON` needs the table's owner.
            ModuleId::Trigger { on, .. } => self.own(on),
            ModuleId::Routine(routine) => {
                self.need(Right::Drop, Securable::Routine(routine.clone()));
            }
            ModuleId::Named(view) => self.need(Right::Drop, rel(view)),
        }
    }

    /// Adds `USAGE` on the schema of every securable named, once, a grant's
    /// target among them whether or not the plan creates it: the statement
    /// names it qualified. A grant on a schema names no schema of its own.
    fn with_schema_usage(mut self) -> Demands {
        let schemas: std::collections::BTreeSet<String> = (self.0.needs.iter())
            .filter_map(|demand| match &demand.on {
                Securable::Relation(o)
                | Securable::Columns(o, _)
                | Securable::AnyColumn(o)
                | Securable::Referrers(o, _)
                | Securable::Type(o)
                | Securable::Search(_, o) => Some(o.schema.clone()),
                Securable::Routine(r) => Some(r.name.schema.clone()),
                Securable::Grant(GrantTarget::Schema(_)) => None,
                Securable::Grant(target) => Some(target.schema().to_owned()),
                Securable::Schema(_) | Securable::Extension(_) => None,
            })
            .collect();
        for schema in schemas {
            self.privilege("USAGE", Securable::Schema(schema));
        }
        self.0
    }
}

/// The privileges any one of which `LOCK TABLE` in a mode stronger than
/// `ROW EXCLUSIVE` checks, on the table and not its columns: an owner that
/// revoked them from itself cannot take it (measured on 16 and 18).
/// `has_table_privilege` reads the list as "any of".
pub(crate) const LOCKS: &str = "UPDATE, DELETE, TRUNCATE";

/// A column set, or any one column where the statement names none: a read
/// of no column is allowed by `SELECT` on any of the table's.
fn columns_or_any(table: &ObjectName, columns: BTreeSet<pbps_model::ColumnName>) -> Securable {
    if columns.is_empty() {
        Securable::AnyColumn(table.clone())
    } else {
        Securable::Columns(table.clone(), columns)
    }
}

#[cfg(test)]
#[path = "demands_tests.rs"]
mod tests;
