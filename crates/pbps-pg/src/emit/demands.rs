#![forbid(clippy::wildcard_enum_match_arm)]
//! What each change's statements spend on PostgreSQL, beside the emitter that
//! writes them (DEC-3443.2).
//!
//! One match over every family and every variant by name. A kind added
//! without an arm here fails to build (E0004), and `forbid`, unlike the
//! workspace's `warn`, cannot be lowered by a local `#[allow]`: a `_ =>` arm
//! fails `clippy` wherever it is written. The source test beside this module
//! pins the attribute, the absence of family-whole arms, `matches!` and
//! `if let`, and one arm per variant.
//!
//! The rules are the engine's, measured on 16 and 18 by the live module
//! `demands3443` of this crate's tests: DDL is authorized by ownership
//! (decision 289), `DROP` by ownership of the object or of its schema, and
//! every statement that names an object needs `USAGE` on its schema (decision
//! 294), which [`demands`] adds once at the end. A probe the pre-flight runs is
//! a function of its change, so its read is stated in the same arm.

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
                for column in table.columns.values() {
                    d.uses(&column.ty);
                }
                // The probe for rows the new partition takes out of a DEFAULT.
                if let Some(default) = beside_default {
                    d.read(default);
                }
                d.0.creates.push(Securable::Relation(name.clone()));
            }
            TableChange::DropTable {
                name, detach_from, ..
            } => {
                if let Some(parent) = detach_from {
                    d.own(parent);
                }
                d.need(Right::Drop, Securable::Relation(name.clone()));
            }
            TableChange::RenameTable { from, to, .. } => {
                d.own(from);
                if from.schema != to.schema {
                    d.create_in(&to.schema);
                }
                d.rename(
                    Securable::Relation(from.clone()),
                    Securable::Relation(to.clone()),
                );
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
                    d.need(Right::Ownership, Securable::Type(type_object(name)));
                }
            },
        },
        Change::Partition(partition) => match partition {
            // Refused by this emitter: a rebuild runs as its parts below.
            PartitionChange::RebuildPartitionedTable(_) => {}
            PartitionChange::CopyTableRows(copy) => {
                d.need(
                    Right::Privilege("SELECT"),
                    Securable::Relation(copy.source.name.clone()),
                );
                d.need(
                    Right::Privilege("INSERT"),
                    Securable::Relation(copy.target.name.clone()),
                );
            }
            // Without the right the engine warns and skips the table, and the
            // apply goes on: advice, not a gap (measured on 16 and 18).
            PartitionChange::AnalyzeTableTree(tree) => {
                d.0.needs.push(Demand {
                    advised: true,
                    ..Demand::new(
                        Right::Ownership,
                        Securable::Relation(tree.parent.name.clone()),
                    )
                });
            }
            PartitionChange::DetachPartition { table, parent, .. }
            | PartitionChange::AttachPartition { table, parent, .. } => {
                d.own(parent);
                d.own(table);
            }
            PartitionChange::SetPartitionDefault { table, .. }
            | PartitionChange::SetPartitionNotNull { table, .. } => d.own(table),
        },
        Change::Column(column) => match column {
            ColumnChange::AddColumn { table, column, .. } => {
                d.own(table);
                d.uses(&column.ty);
            }
            ColumnChange::RenameColumn {
                table, from, to, ..
            } => {
                d.own(table);
                d.rename(
                    Securable::Columns(table.clone(), [from.clone()].into()),
                    Securable::Columns(table.clone(), [to.clone()].into()),
                );
            }
            ColumnChange::AlterColumnType { column, to, .. } => {
                d.own(&column.table);
                d.uses(to);
                // The conversion probe reads the column's rows.
                d.read(&column.table);
            }
            ColumnChange::AlterColumnNullability {
                column,
                to_nullable,
                ..
            } => {
                d.own(&column.table);
                if !to_nullable {
                    d.read(&column.table);
                }
            }
            ColumnChange::DropColumn { column, .. }
            | ColumnChange::AlterColumnDefault { column, .. }
            | ColumnChange::AlterColumnExpression { column, .. }
            | ColumnChange::AlterColumnNumbering { column, .. } => d.own(&column.table),
            // SQL Server's, refused here; and a deprecation is no statement.
            ColumnChange::AddComputedColumn { .. }
            | ColumnChange::DropComputedColumn { .. }
            | ColumnChange::SetColumnDeprecated { .. } => {}
        },
        Change::Constraint(constraint) => match constraint {
            ConstraintChange::SetPrimaryKey { table, to, .. } => {
                d.own(table);
                if to.is_some() {
                    d.read(table);
                    d.index_in(table);
                }
            }
            ConstraintChange::SetExclusion { table, to, .. } => {
                d.own(table);
                if to.is_some() {
                    d.read(table);
                    d.index_in(table);
                }
            }
            ConstraintChange::AddUnique { table, .. } => {
                d.own(table);
                d.read(table);
                d.index_in(table);
            }
            ConstraintChange::AddCheck { table, .. } => {
                d.own(table);
                d.read(table);
            }
            ConstraintChange::AddForeignKey {
                table, constraint, ..
            } => {
                d.own(table);
                d.read(table);
                // Authorized on the referenced side, per column (#215,
                // decision 440), and its probe reads those columns.
                let parent = Securable::Columns(
                    constraint.references_table.clone(),
                    constraint.references_columns.iter().cloned().collect(),
                );
                d.need(Right::Privilege("REFERENCES"), parent.clone());
                d.need(Right::Privilege("SELECT"), parent);
            }
            ConstraintChange::DropForeignKey { table, name } => {
                d.own(table);
                d.0.drops_keys.push((table.clone(), name.raw().to_owned()));
            }
            ConstraintChange::DropUnique { table, .. }
            | ConstraintChange::DropCheck { table, .. } => {
                d.own(table);
            }
        },
        Change::Index(index) => match index {
            IndexChange::BuildPartitionedIndex(build) => {
                d.own(&build.parent.name);
                d.index_in(&build.parent.name);
                for clone in &build.clones {
                    d.own(&clone.leaf.name);
                    d.index_in(&clone.leaf.name);
                }
            }
            // An index's owner is its table's: there is no other to ask.
            IndexChange::SetIndexStorageParameters { table, .. } => d.own(table),
            IndexChange::AddIndex { table, .. } => {
                d.own(table);
                d.index_in(table);
            }
            IndexChange::DropIndex { table, .. } => {
                d.need(Right::Drop, Securable::Relation(table.clone()));
            }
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
                d.need(
                    Right::Privilege("INSERT"),
                    Securable::Columns(table.clone(), columns),
                );
                d.key(table, key_column);
            }
            RowChange::UpdateRow {
                table,
                key_column,
                columns,
                ..
            } => {
                let set = columns.keys().cloned().collect();
                d.need(
                    Right::Privilege("UPDATE"),
                    Securable::Columns(table.clone(), set),
                );
                d.key(table, key_column);
            }
            // The reference-row delete. Its probe and its in-statement guard
            // read every table whose key references this one, as the apply
            // login, through the catalog: the plan does not name them.
            RowChange::DeleteRow {
                table, key_column, ..
            } => {
                d.need(
                    Right::Privilege("DELETE"),
                    Securable::Relation(table.clone()),
                );
                d.key(table, key_column);
                d.need(
                    Right::Privilege("SELECT"),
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
            | TypeValueChange::AlterDomain { name, .. } => {
                d.need(Right::Ownership, Securable::Type(type_object(name)));
            }
            TypeValueChange::EnumRebuild {
                name, tmp, step, ..
            } => match step {
                pbps_model::EnumRebuildStep::Create { .. } => {
                    d.create_in(tmp.schema());
                    d.0.creates.push(Securable::Type(type_object(tmp)));
                }
                pbps_model::EnumRebuildStep::Retype { column, .. } => {
                    d.own(&column.table);
                    d.need(Right::Privilege("USAGE"), Securable::Type(type_object(tmp)));
                }
                pbps_model::EnumRebuildStep::Swap { .. } => {
                    d.need(Right::Drop, Securable::Type(type_object(name)));
                    d.need(Right::Ownership, Securable::Type(type_object(tmp)));
                    d.rename(
                        Securable::Type(type_object(tmp)),
                        Securable::Type(type_object(name)),
                    );
                }
            },
        },
        // Refused by this emitter: the principal is the cluster's, and the
        // refusal hands a human the statement (ADR-0010 §3). Nothing runs.
        Change::Role(role) => match role {
            RoleChange::CreateRole { .. }
            | RoleChange::DropRole { .. }
            | RoleChange::RenameRole { .. } => {}
        },
        Change::Type(ty) => match ty {
            TypeChange::CreateType {
                name, definition, ..
            } => {
                d.create_in(name.schema());
                if let pbps_model::ManagedType::Domain { base, .. } = definition.as_ref() {
                    d.uses(base);
                }
                d.0.creates.push(Securable::Type(type_object(name)));
            }
            TypeChange::DropType { name, .. } => {
                d.need(Right::Drop, Securable::Type(type_object(name)));
            }
            TypeChange::RenameType { from, to, .. } => {
                d.need(Right::Ownership, Securable::Type(type_object(from)));
                if from.schema() != to.schema() {
                    d.create_in(to.schema());
                }
                d.rename(
                    Securable::Type(type_object(from)),
                    Securable::Type(type_object(to)),
                );
            }
        },
        Change::Extension(extension) => match extension {
            ExtensionChange::CreateExtension {
                name, definition, ..
            } => {
                d.need(
                    Right::Install(definition.version.clone()),
                    Securable::Extension(name.raw().to_owned()),
                );
                // No `CREATE` on `definition.schema`: a trusted script runs as
                // the bootstrap superuser, an untrusted one needs a superuser
                // anyway (measured, DEC-3443.2).
                d.0.creates
                    .push(Securable::Extension(name.raw().to_owned()));
            }
            ExtensionChange::DropExtension { name, .. }
            | ExtensionChange::UpdateExtension { name, .. } => {
                d.need(
                    Right::Ownership,
                    Securable::Extension(name.raw().to_owned()),
                );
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
                if from.name.schema() != to.name.schema() {
                    d.create_in(to.name.schema());
                }
                d.rename(search_object(from), search_object(to));
            }
        },
    }
    d.with_schema_usage()
}

fn type_object(name: &TypeRef) -> ObjectName {
    ObjectName::new(name.schema(), name.name())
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

    fn own(&mut self, table: &ObjectName) {
        self.need(Right::Ownership, Securable::Relation(table.clone()));
    }

    fn create_in(&mut self, schema: &str) {
        self.need(
            Right::Privilege("CREATE"),
            Securable::Schema(schema.to_owned()),
        );
    }

    /// A new index goes into its table's schema, and `DefineIndex` checks
    /// `CREATE` there again even for the table's owner; a retype's rebuild of
    /// existing indexes does not (measured, DEC-3443.2).
    fn index_in(&mut self, table: &ObjectName) {
        self.create_in(&table.schema);
    }

    /// A pre-flight probe's read of the table's rows.
    fn read(&mut self, table: &ObjectName) {
        self.need(
            Right::Privilege("SELECT"),
            Securable::Relation(table.clone()),
        );
    }

    /// A row statement finds its row by the key column.
    fn key(&mut self, table: &ObjectName, key: &pbps_model::ColumnName) {
        self.need(
            Right::Privilege("SELECT"),
            Securable::Columns(table.clone(), [key.clone()].into()),
        );
    }

    /// `USAGE` on a declared type a column or domain is built on.
    fn uses(&mut self, ty: &ColumnType) {
        if let Some(user) = ty.type_ref() {
            self.need(
                Right::Privilege("USAGE"),
                Securable::Type(type_object(user)),
            );
        }
    }

    fn rename(&mut self, from: Securable, to: Securable) {
        self.0.renames.push((from, to));
    }

    fn create_module(&mut self, id: &ModuleId) {
        match id {
            // `TRIGGER` on its table, which ownership also gives. The
            // function it runs is named only inside the definition, which
            // this tool does not parse (ADR-0009 §1).
            ModuleId::Trigger { on, .. } => {
                self.need(Right::Privilege("TRIGGER"), Securable::Relation(on.clone()));
            }
            ModuleId::Routine(routine) => {
                self.create_in(&routine.name.schema);
                self.0.creates.push(Securable::Routine(routine.clone()));
            }
            ModuleId::Named(view) => {
                self.create_in(&view.schema);
                self.0.creates.push(Securable::Relation(view.clone()));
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
            ModuleId::Named(view) => self.need(Right::Drop, Securable::Relation(view.clone())),
        }
    }

    /// Adds `USAGE` on the schema of every securable named, once (decision
    /// 294). A grant's target is left out: its own question asks the schema.
    fn with_schema_usage(mut self) -> Demands {
        let schemas: std::collections::BTreeSet<String> = self
            .0
            .needs
            .iter()
            .filter_map(|demand| schema_of(&demand.on))
            .collect();
        for schema in schemas {
            self.need(Right::Privilege("USAGE"), Securable::Schema(schema));
        }
        self.0
    }
}

fn schema_of(on: &Securable) -> Option<String> {
    match on {
        Securable::Relation(o)
        | Securable::Columns(o, _)
        | Securable::Referrers(o, _)
        | Securable::Type(o)
        | Securable::Search(_, o) => Some(o.schema.clone()),
        Securable::Routine(r) => Some(r.name.schema.clone()),
        Securable::Schema(_)
        | Securable::Database
        | Securable::Extension(_)
        | Securable::Grant(_) => None,
    }
}

#[cfg(test)]
#[path = "demands_tests.rs"]
mod tests;
