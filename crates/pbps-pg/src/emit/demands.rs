#![forbid(clippy::wildcard_enum_match_arm)]
//! What each change's statements spend on PostgreSQL, beside the emitter that
//! writes them (DEC-3443.2). `forbid`, unlike the workspace's `warn`, cannot
//! be lowered by a local `#[allow]`. A read inside a statement is stated in
//! its change's arm; a pre-flight probe's is not, since `doctor --plan`
//! explains apply's own probes (DEC-3443.1). `USAGE` on each named schema
//! (decision 294) is added at the end.

use std::collections::BTreeSet;

use crate::quote;
use pbps_db::doctor::{Demand, Demands, Renaming, Right, Securable};
use pbps_model::{
    Change, ColumnChange, ColumnType, CommentTarget, ConstraintChange, ExtensionChange,
    GrantChange, GrantTarget, IndexChange, ModuleChange, ModuleId, ObjectName, PartitionChange,
    Permission, PolicyChange, RoleChange, RowChange, SearchChange, TableChange,
    TablePropertyChange, TypeChange, TypeRef, TypeValueChange,
};

/// What `change` spends, and what it creates and renames: its arm's, and
/// what apply's guards around its `statements` lock (`guards`).
pub(crate) fn demands(change: &Change, statements: &[pbps_dialect::Statement]) -> Demands {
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
                for (column, spec) in &table.columns {
                    d.uses(&spec.ty);
                    d.numbered(&name.column(column.clone()), &spec.value_source);
                }
                // The move out of a DEFAULT (emit.rs `beside_its_default`):
                // the new table is made `LIKE` its parent, the DEFAULT's rows
                // of its range are counted `FOR UPDATE` and moved with
                // `DELETE ... RETURNING` into it. Allowed to move a row, it
                // first reads what references the rows it moves.
                // It locks the DEFAULT `SHARE` first, and its rows with
                // `UPDATE` on any one column (measured).
                if let (Some(default), Some(of)) = (beside_default, &table.partition_of) {
                    d.privilege("SELECT", rel(&of.parent));
                    d.privilege("SELECT", rel(default));
                    d.privilege(crate::lock::Mode::Share.right(), rel(default));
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
                // Both the move (`SET SCHEMA`) and the rename check `CREATE`
                // on the schema the table ends up in, even within one schema
                // (measured on 16 and 18, DEC-3443.3).
                d.create_in(&to.schema);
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
                let (source, mode) = crate::rebuild::window_lock(copy);
                d.privilege(mode.right(), rel(source));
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
                // `DETACH PARTITION` needs the parent's owner alone (measured
                // on 16 and 18); renaming the clones it leaves alters the
                // partition too, under a lock on its parent. Named qualified
                // either way, the partition needs its schema's `USAGE`.
                d.own(parent);
                d.privilege("USAGE", Securable::Schema(table.schema.clone()));
                // The batch locks the parent whenever it renames anything.
                if crate::emit::detach_renames(names) {
                    d.privilege(LOCKS, rel(parent));
                }
                // What a rename spends is asked only where it runs. An index
                // clone is renamed `IF c <> new name`: ownership of the
                // partition and `CREATE` on its schema (`ALTER INDEX` checks
                // it; a constraint's rename does not), each guarded by that
                // rename. A constraint clone's rename is also guarded in the
                // SQL, but not resolvable here, so its ownership stays.
                if crate::emit::detach_renames_constraint(names) {
                    d.own(table);
                }
                for n in crate::emit::detach_renamed_indexes(names) {
                    let to = n.name.as_ref().map_or("", |to| to.raw());
                    let renaming = Renaming::IndexClone {
                        partition: table.clone(),
                        parent: parent.clone(),
                        index: n.parent.raw().to_owned(),
                        to: to.to_owned(),
                    };
                    d.need_while(Right::Ownership, rel(table), renaming.clone());
                    d.need_while(
                        Right::Privilege("CREATE"),
                        Securable::Schema(table.schema.clone()),
                        renaming,
                    );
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
                let on = table.column(name.clone());
                d.numbered(&on, &column.value_source);
                // A `serial` is a DEFAULT of `nextval`, and its sequence is
                // given to the table's owner before it is linked to the
                // column (emit/column.rs). Measured on 16 and 18: a table
                // with rows evaluates the DEFAULT for each of them, which
                // spends `USAGE` or `UPDATE` on the new sequence, and an
                // empty one evaluates nothing. Nothing in the change says
                // which it is, so the right is asked either way: a login
                // without it is over-asked for an empty table (DEC-3443.2).
                if let pbps_model::ValueSource::Sequence(_) = &column.value_source {
                    d.privilege(NEXTVAL, Securable::Grant(GrantTarget::Sequence(on)));
                    d.need(Right::GiveToOwner, rel(table));
                }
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
            ColumnChange::AlterColumnType {
                column,
                to,
                from_nullable,
                to_nullable,
                through_external_partitions,
                ..
            } => {
                d.own(&column.table);
                d.uses(to);
                if !from_nullable && *to_nullable && *through_external_partitions {
                    d.clears_external_partitions(column);
                }
            }
            ColumnChange::AlterColumnNullability {
                column,
                to_nullable,
                through_external_partitions,
                ..
            } => {
                d.own(&column.table);
                if *to_nullable && *through_external_partitions {
                    d.clears_external_partitions(column);
                }
            }
            ColumnChange::AlterColumnExpression { column, .. } => d.own(&column.table),
            // The DEFAULT, and with a `serial`'s its sequence, are gone for
            // an insert after the change.
            ColumnChange::DropColumn { column, .. }
            | ColumnChange::AlterColumnDefault { column, .. } => {
                d.own(&column.table);
                d.0.defaults_gone.push(column.clone());
            }
            // A source put on continues past the column's values, which the
            // block reads (emit.rs `numbering`); one retuned in place does
            // neither. One converted from another that counts the same way
            // continues past the old counter, which the block reads too.
            ColumnChange::AlterColumnNumbering {
                column, from, to, ..
            } => {
                d.own(&column.table);
                // A retune that renames the owned sequence: `ALTER SEQUENCE
                // ... RENAME` checks `CREATE` on its schema.
                if let Some(name) = crate::emit::sequence_renamed(from, to) {
                    let to = name.to_owned();
                    let renaming = Renaming::Sequence {
                        column: column.clone(),
                        to,
                    };
                    d.create_in_while(&column.table.schema, renaming);
                }
                if crate::emit::numbering_locks(from, to) {
                    d.privilege(LOCKS, rel(&column.table));
                }
                // Given up or replaced: an insert after it calls no longer
                // what the DEFAULT called before the plan.
                if crate::emit::numbering_locks(from, to) {
                    d.0.defaults_gone.push(column.clone());
                }
                if pbps_model::NumberingKind::installed(from, to) {
                    d.numbered(column, to);
                    let read = [column.name.clone()].into();
                    d.privilege("SELECT", Securable::Columns(column.table.clone(), read));
                    // Two sequences, told apart: the old one's counter is
                    // read, and the one the change creates is moved past it
                    // with `setval`, which spends `UPDATE` (`USAGE` alone is
                    // refused; measured on 16 and 18), even on an empty
                    // table.
                    if crate::emit::continues_counter(from, to) {
                        d.privilege("SELECT", Securable::Replaced(column.clone()));
                    }
                    let new = pbps_model::GrantTarget::Sequence(column.clone());
                    d.privilege("UPDATE", Securable::Grant(new));
                    // A `serial`'s sequence is given to the table's owner.
                    if let pbps_model::ValueSource::Sequence(_) = to {
                        d.need(Right::GiveToOwner, rel(&column.table));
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
        Change::Row(written) => match written {
            // The columns the INSERT names, as the emitter names them
            // (`row_write`); a DEFAULT of a column it leaves out may call
            // `nextval`, on a sequence the catalog says.
            RowChange::InsertRow { table, .. } => {
                if let Some(write) = crate::data_triggers::row_write(written) {
                    if let pbps_dialect::RowOperation::Insert { columns } = &write.operation {
                        let named = Securable::Columns(table.clone(), columns.clone());
                        d.privilege("INSERT", named);
                    }
                    d.privilege(NEXTVAL, Securable::Numbered(write));
                }
                d.reads(table, written);
            }
            RowChange::UpdateRow { table, columns, .. } => {
                let set = columns.keys().cloned().collect();
                d.privilege("UPDATE", Securable::Columns(table.clone(), set));
                d.reads(table, written);
            }
            // Its in-statement guard reads every table whose key references
            // this one, as the apply login, through the catalog: the plan
            // does not name them.
            RowChange::DeleteRow { table, .. } => {
                d.privilege("DELETE", rel(table));
                // The guard locks the row `FOR UPDATE` first: `UPDATE` on
                // any one column (measured, DEC-3443.2).
                d.privilege("UPDATE", Securable::AnyColumn(table.clone()));
                d.reads(table, written);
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
            | TypeValueChange::AlterDomain { name, .. } => d.need(Right::Ownership, ty(name)),
            // The retained expressions' tables are locked before the plan's
            // first statement (`retained::hold`).
            TypeValueChange::RenameEnumValue { name, retained, .. } => {
                d.need(Right::Ownership, ty(name));
                for e in retained {
                    let (table, mode) = crate::retained::held_lock(e);
                    d.privilege(mode.right(), rel(table));
                }
            }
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
            SearchChange::CreateSearch {
                name, definition, ..
            } => {
                d.create_in(name.name.schema());
                d.0.creates.push(search_object(name));
                d.mapped(None, definition);
            }
            SearchChange::DropSearch { name, .. } => d.need(Right::Drop, search_object(name)),
            SearchChange::AlterSearchMapping {
                name,
                before,
                after,
                ..
            } => {
                d.need(Right::Ownership, search_object(name));
                d.mapped(Some(before), after);
            }
            SearchChange::AlterSearchDictionary { name, .. } => {
                d.need(Right::Ownership, search_object(name));
            }
            SearchChange::RenameSearch { from, to, .. } => {
                d.need(Right::Ownership, search_object(from));
                // `AlterObjectRename_internal` checks `CREATE` on the schema,
                // and a search rename never leaves it (DEC-2728.5).
                d.create_in(to.name.schema());
                d.rename(search_object(from), search_object(to));
            }
        },
    }
    d.guards(statements);
    d.with_schema_usage(statements)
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

    /// A right spent only by a rename the statement runs where the object
    /// does not already carry the new name.
    fn need_while(&mut self, right: Right, on: Securable, renaming: Renaming) {
        self.0
            .needs
            .push(Demand::new(right, on).while_renaming(renaming));
    }

    fn create_in_while(&mut self, schema: &str, renaming: Renaming) {
        let on = Securable::Schema(schema.to_owned());
        self.need_while(Right::Privilege("CREATE"), on, renaming);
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
        // An identity's sequence is the engine's to call; a `serial`'s is
        // called by its column's DEFAULT, as the inserting role.
        match source {
            pbps_model::ValueSource::Sequence(_) => self.0.serials.push(column.clone()),
            pbps_model::ValueSource::None
            | pbps_model::ValueSource::Default(_)
            | pbps_model::ValueSource::Identity(_)
            | pbps_model::ValueSource::Generated(_) => {}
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

    /// A row statement finds its row by the key column and holds it to the
    /// recorded cells it compares (`row_reads`).
    fn reads(&mut self, table: &ObjectName, row: &RowChange) {
        let read = crate::emit::row::row_reads(row);
        self.privilege("SELECT", Securable::Columns(table.clone(), read));
    }

    /// A configuration's mapping steps name each dictionary qualified, in
    /// whatever schema it is (`search::mapping_steps`, as the emitter writes
    /// them).
    fn mapped(
        &mut self,
        before: Option<&pbps_model::SearchObject>,
        after: &pbps_model::SearchObject,
    ) {
        let mappings = |o: &pbps_model::SearchObject| match o {
            pbps_model::SearchObject::Config { mappings, .. } => Some(mappings.clone()),
            pbps_model::SearchObject::Dictionary { .. } => None,
        };
        let (Some(now), was) = (mappings(after), before.and_then(mappings)) else {
            return;
        };
        let steps = pbps_model::search::mapping_steps(&was.unwrap_or_default(), &now);
        for dictionary in steps.iter().flat_map(|step| &step.dictionaries) {
            let schema = Securable::Schema(dictionary.schema().to_owned());
            self.privilege("USAGE", schema);
        }
    }

    /// What apply's guards around the statements lock, by the functions
    /// they lock by, each in its mode's right (DEC-3443.2): a drop
    /// requirement's tables, which it also counts; a row write's table and
    /// the closure the data-trigger guard follows from it; a rehearsed
    /// statement's held relations.
    fn guards(&mut self, statements: &[pbps_dialect::Statement]) {
        for statement in statements {
            if let Some(guard) = &statement.drop_guard {
                // The guard counts the rows a drop requirement forbids,
                // reading the table it drops (DEC-2400.2).
                self.privilege("SELECT", rel(&guard.table));
                for table in crate::drop_requirements::lock_targets(guard) {
                    self.privilege(crate::drop_requirements::LOCK.right(), rel(table));
                }
            }
            if let Some(write) = crate::data_triggers::guarded_write(statement) {
                let right = crate::data_triggers::LOCK.right();
                self.privilege(right, rel(&write.table));
                self.privilege(right, Securable::Reached(write.clone()));
            }
            if let Some(pinned) = &statement.rehearsal_pin {
                for (table, mode) in crate::adoption::hold_locks(pinned) {
                    self.privilege(mode.right(), rel(table));
                }
            }
        }
    }

    /// `USAGE` on a declared type a column or domain is built on.
    fn uses(&mut self, column: &ColumnType) {
        if let Some(user) = column.type_ref() {
            self.privilege("USAGE", ty(user));
        }
    }

    /// A loosened `NOT NULL` on a parent with external partitions appends a
    /// statement per partition that kept its own (`clear_external_partitions`):
    /// `ALTER TABLE <partition> ALTER COLUMN ... DROP NOT NULL`, which needs
    /// that partition's owner and `USAGE` on its schema (measured on 16 and
    /// 18). The plan lists none of them, so the answer finds them.
    fn clears_external_partitions(&mut self, column: &pbps_model::ColumnRef) {
        let children = Securable::Children(column.table.clone(), column.name.clone());
        self.need(Right::Ownership, children);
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
            // `CREATE FUNCTION`'s validator checks `EXECUTE` on the routine
            // it has just made, which its owner holds only by the deployer's
            // default ACL (measured on 16 and 18, sql and plpgsql alike).
            ModuleId::Routine(routine) => {
                self.create_in(&routine.name.schema);
                self.privilege("EXECUTE", Securable::Routine(routine.clone()));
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
    ///
    /// What the change creates is named too where a later statement of it
    /// names it again: creating needs `CREATE` alone, and naming the new
    /// object, in a mapping, a comment or any other statement, needs `USAGE`
    /// (measured on 16 and 18). The emitter writes every name qualified and
    /// quoted, so a statement names the object when it holds that spelling.
    fn with_schema_usage(mut self, statements: &[pbps_dialect::Statement]) -> Demands {
        let named_again = |on: &Securable| {
            let spelled = |o: &ObjectName| {
                Some(format!(
                    "{}.{}",
                    quote(&o.schema).ok()?,
                    quote(&o.name).ok()?
                ))
            };
            let spelling = match on {
                Securable::Relation(o) | Securable::Type(o) | Securable::Search(_, o) => spelled(o),
                Securable::Routine(r) => spelled(&r.name),
                Securable::Schema(_)
                | Securable::Columns(..)
                | Securable::AnyColumn(_)
                | Securable::Referrers(..)
                | Securable::Children(..)
                | Securable::Reached(_)
                | Securable::Numbered(_)
                | Securable::Replaced(_)
                | Securable::Extension(_)
                | Securable::Grant(_) => None,
            };
            spelling.is_some_and(|s| statements.iter().filter(|st| st.sql.contains(&s)).count() > 1)
        };
        // A rename's target is named only by its final spelling, which the
        // second statement of a move-and-rename never uses: that statement
        // names the object by its new schema and the old name. So a schema a
        // rename moves into needs `USAGE` where the change both moves and
        // renames (measured on 16 and 18, DEC-3443.4); a move alone names it
        // bare, as `CREATE` alone covers. Read from the change, never from
        // the SQL text, which a quoted schema name can imitate.
        let into = self.0.renames.iter().filter_map(moved_and_renamed);
        let named = self.0.needs.iter().map(|demand| &demand.on);
        let created = self.0.creates.iter().filter(|on| named_again(on));
        let schemas: std::collections::BTreeSet<String> = named
            .chain(created)
            .filter_map(schema_of)
            .chain(into)
            .collect();
        for schema in schemas {
            self.privilege("USAGE", Securable::Schema(schema));
        }
        self.0
    }
}

/// The schema a rename moves an object into, where it also changes the
/// object's name: the emitter then writes `SET SCHEMA` and a `RENAME`
/// naming the object in that schema.
fn moved_and_renamed((from, to): &(Securable, Securable)) -> Option<String> {
    let (Securable::Relation(from) | Securable::Type(from) | Securable::Search(_, from)) = from
    else {
        return None;
    };
    let (Securable::Relation(to) | Securable::Type(to) | Securable::Search(_, to)) = to else {
        return None;
    };
    (from.schema != to.schema && from.name != to.name).then(|| to.schema.clone())
}

/// The schema a statement names `on` in, qualified.
fn schema_of(on: &Securable) -> Option<String> {
    match on {
        Securable::Relation(o)
        | Securable::Columns(o, _)
        | Securable::AnyColumn(o)
        | Securable::Referrers(o, _)
        | Securable::Type(o)
        | Securable::Search(_, o) => Some(o.schema.clone()),
        // The sequences are named by OID in their DEFAULTs: no schema's
        // `USAGE` (measured on 16 and 18).
        Securable::Numbered(_) => None,
        // Each child's own schema is asked with it, as the answer finds it.
        Securable::Children(..) => None,
        // Read by the name `pg_get_serial_sequence` gives, in its schema.
        Securable::Replaced(c) => Some(c.table.schema.clone()),
        Securable::Reached(write) => Some(write.table.schema.clone()),
        Securable::Routine(r) => Some(r.name.schema.clone()),
        Securable::Grant(GrantTarget::Schema(_)) => None,
        Securable::Grant(target) => Some(target.schema().to_owned()),
        Securable::Schema(_) | Securable::Extension(_) => None,
    }
}

/// What `nextval` checks on a sequence: either privilege, not `SELECT`
/// (measured on 16 and 18 with an insert leaving a `serial` column out, and
/// into a partition whose DEFAULT calls its root's sequence).
/// `has_sequence_privilege` and the default ACL read the list as "any of".
pub(crate) const NEXTVAL: &str = "USAGE, UPDATE";

/// The right of the emitter's own `ACCESS EXCLUSIVE` locks
/// ([`crate::lock::Mode::right`]).
pub(crate) const LOCKS: &str = crate::lock::Mode::AccessExclusive.right();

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
