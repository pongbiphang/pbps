#![forbid(clippy::wildcard_enum_match_arm)]
//! What each change's statements spend on PostgreSQL, beside the emitter that
//! writes them (DEC-3443.2). `forbid`, unlike the workspace's `warn`, cannot
//! be lowered by a local `#[allow]`. A probe's read is stated in its change's
//! arm; `USAGE` on each named schema (decision 294) is added at the end.

use pbps_db::doctor::{Demand, Demands, Right, Securable};
use pbps_model::{
    Change, ColumnChange, ColumnType, CommentTarget, ConstraintChange, ExtensionChange,
    GrantChange, IndexChange, ModuleChange, ModuleId, ObjectName, PartitionChange, Permission,
    PolicyChange, RoleChange, RowChange, SearchChange, TableChange, TablePropertyChange,
    TypeChange, TypeRef, TypeValueChange,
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
                // `DELETE ... RETURNING` into it.
                if let (Some(default), Some(of)) = (beside_default, &table.partition_of) {
                    d.privilege("SELECT", rel(&of.parent));
                    for word in ["SELECT", "UPDATE", "DELETE"] {
                        d.privilege(word, rel(default));
                    }
                    d.privilege("INSERT", rel(name));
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
            PartitionChange::CopyTableRows(copy) => {
                d.privilege("SELECT", rel(&copy.source.name));
                d.privilege("INSERT", rel(&copy.target.name));
            }
            // Without the right the engine warns and skips the table, and the
            // apply goes on: advice, not a gap.
            PartitionChange::AnalyzeTableTree(tree) => d.0.needs.push(Demand {
                advised: true,
                ..Demand::new(Right::Ownership, rel(&tree.parent.name))
            }),
            PartitionChange::DetachPartition { table, parent, .. }
            | PartitionChange::AttachPartition { table, parent, .. } => {
                d.own(parent);
                d.own(table);
            }
            // A partition's own NOT NULL is counted first, as a column's is.
            PartitionChange::SetPartitionNotNull {
                table, not_null, ..
            } => d.altered(table, *not_null),
            PartitionChange::SetPartitionDefault { table, .. } => d.own(table),
        },
        Change::Column(column) => match column {
            ColumnChange::AddColumn { table, column, .. } => {
                d.own(table);
                d.uses(&column.ty);
                d.numbered(table, &column.value_source);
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
            // The conversion probe reads the column's rows.
            ColumnChange::AlterColumnType { column, to, .. } => {
                d.own(&column.table);
                d.uses(to);
                d.read(&column.table);
            }
            ColumnChange::AlterColumnNullability {
                column,
                to_nullable,
                ..
            } => d.altered(&column.table, !to_nullable),
            ColumnChange::DropColumn { column, .. }
            | ColumnChange::AlterColumnDefault { column, .. }
            | ColumnChange::AlterColumnExpression { column, .. } => d.own(&column.table),
            // A source put on continues past the column's values, which the
            // block reads (emit.rs `numbering`); one retuned in place does
            // neither.
            ColumnChange::AlterColumnNumbering {
                column, from, to, ..
            } => {
                d.own(&column.table);
                if pbps_model::NumberingKind::installed(from, to) {
                    d.numbered(&column.table, to);
                    let read = [column.name.clone()].into();
                    d.privilege("SELECT", Securable::Columns(column.table.clone(), read));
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
            ConstraintChange::AddCheck { table, .. } => d.altered(table, true),
            ConstraintChange::AddForeignKey {
                table, constraint, ..
            } => {
                d.altered(table, true);
                // Authorized on the referenced side, per column (#215,
                // decision 440), and its probe reads those columns.
                let parent = Securable::Columns(
                    constraint.references_table.clone(),
                    constraint.references_columns.iter().cloned().collect(),
                );
                d.privilege("REFERENCES", parent.clone());
                d.probed(parent);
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
            // A unique one is counted first (preflight/index.rs): over its
            // key columns, or the whole table under a predicate, which is
            // text this tool does not parse (ADR-0009 §1). One over an
            // expression is left unchecked, and read by no probe.
            IndexChange::AddIndex { table, index, .. } => {
                d.indexed(table);
                match (index.unique, index.column_keys(), &index.filter) {
                    (true, Some(keys), None) => {
                        d.probed(Securable::Columns(
                            table.clone(),
                            keys.into_iter().collect(),
                        ));
                    }
                    (true, Some(_), Some(_)) => d.read(table),
                    (true, None, _) | (false, ..) => {}
                }
            }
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
            // Its probe and its in-statement guard read every table whose key
            // references this one, as the apply login, through the catalog:
            // the plan does not name them.
            RowChange::DeleteRow {
                table, key_column, ..
            } => {
                d.privilege("DELETE", rel(table));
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

    /// A pre-flight probe's read (`Demand::probe`).
    fn probed(&mut self, on: Securable) {
        let need = Demand::new(Right::Privilege("SELECT"), on);
        self.0.needs.push(Demand {
            probe: true,
            ..need
        });
    }

    /// A pre-flight probe's read of the table's rows.
    fn read(&mut self, table: &ObjectName) {
        self.probed(rel(table));
    }

    /// A numbering source put on a column creates its sequence, an
    /// identity's too, in the table's schema (measured: `CREATE` there).
    fn numbered(&mut self, table: &ObjectName, source: &pbps_model::ValueSource) {
        if pbps_model::NumberingKind::of(source).is_some() {
            self.create_in(&table.schema);
        }
    }

    /// An `ALTER TABLE`, and the probe of what it adds when `probed`.
    fn altered(&mut self, table: &ObjectName, probed: bool) {
        self.own(table);
        if probed {
            self.read(table);
        }
    }

    /// A new index goes into its table's schema, and `DefineIndex` checks
    /// `CREATE` there again even for the table's owner; a retype's rebuild of
    /// existing indexes does not.
    fn indexed(&mut self, table: &ObjectName) {
        self.own(table);
        self.create_in(&table.schema);
    }

    /// A key constraint: probed and indexed when one is added.
    fn keyed(&mut self, table: &ObjectName, added: bool) {
        self.altered(table, added);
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

    /// Adds `USAGE` on the schema of every securable named, once. A grant's
    /// target is left out: its own question asks the schema.
    fn with_schema_usage(mut self) -> Demands {
        let schemas: std::collections::BTreeSet<String> = (self.0.needs.iter())
            .filter_map(|demand| match &demand.on {
                Securable::Relation(o)
                | Securable::Columns(o, _)
                | Securable::Referrers(o, _)
                | Securable::Type(o)
                | Securable::Search(_, o) => Some(o.schema.clone()),
                Securable::Routine(r) => Some(r.name.schema.clone()),
                Securable::Schema(_) | Securable::Extension(_) | Securable::Grant(_) => None,
            })
            .collect();
        for schema in schemas {
            self.privilege("USAGE", Securable::Schema(schema));
        }
        self.0
    }
}

#[cfg(test)]
#[path = "demands_tests.rs"]
mod tests;
