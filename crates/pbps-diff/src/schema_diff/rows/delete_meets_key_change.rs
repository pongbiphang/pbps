//! A plan that deletes rows of a table and also changes what references it
//! is refused (DEC-3439.1).
//!
//! The pre-delete probe counts the rows that reference a deleted row over the
//! keys, columns and partitions as they are stored before the first statement.
//! A key the plan adds, drops or restates, a referencing column it renames,
//! converts, fills or re-defaults, and a partition of a table holding such a
//! key that it brings in or takes out, would make that count an answer about
//! another schema. Refusing the combination once, here, spares every engine's
//! probe from simulating it.
//!
//! This is a question about a plan that is applied, so the read-only comparisons
//! (`verify`, `state diff`, `diff --db`) do not ask it: two plans applied one
//! after the other read as one difference there, and it is not a fault.

use super::*;
use crate::identity::type_refs::{TypeIdentity, TypeResolver, TypeSide};
use pbps_model::plan_names::{At, Holder, PlanNames};
use pbps_model::{ColumnRef, DomainDelta, DomainHalf, IdsIndex, Uid};

/// What reaches the rows of one table a plan deletes from.
struct Reach<'a> {
    table: &'a TableName,
    /// The referencing columns of every foreign key into it, on either side.
    columns: BTreeSet<&'a Uid>,
    /// The tables those keys are declared on.
    tables: BTreeSet<&'a Uid>,
    /// The declared keys' columns by the table that declares the key and the
    /// name the column has there, for the steps that name a column without its
    /// identity: one partition's default, and a computed column.
    named: BTreeSet<(&'a Uid, &'a ColumnName)>,
    /// The changes to them, in plan order.
    what: Vec<String>,
}

impl Reach<'_> {
    fn note(&mut self, what: String) {
        if !self.what.contains(&what) {
            self.what.push(what);
        }
    }
}

/// One refusal per table `plan` deletes rows of and changes the references to.
///
/// `plan` is the differ's ordered list. `rebound` holds the steps a resolver
/// puts back on it afterwards, of which only an added key can matter: a key it
/// drops it adds again.
pub(crate) fn refuse_deletes_beside_reference_changes(
    base: Side<'_>,
    declared: Side<'_>,
    plan: &[PlannedChange],
    rebound: &[PlannedChange],
) -> Vec<DiffError> {
    let deleted: BTreeSet<&TableName> = plan
        .iter()
        .filter_map(|p| {
            if let Change::Row(RowChange::DeleteRow { table, .. }) = &p.change {
                Some(table)
            } else {
                None
            }
        })
        .collect();
    if deleted.is_empty() {
        return Vec::new();
    }
    // The renames are followed by identity, not by name: a table or a column
    // under a new name, or under a name another one held, is the one its uid
    // says (DEC-1770.1).
    let names = match PlanNames::of(plan, declared.ids) {
        Ok(names) => names,
        Err(why) => {
            return vec![DiffError::DeleteReachUnanswered {
                reason: why.to_string(),
            }];
        }
    };
    let before = base.ids.index();
    let after = declared.ids.index();
    let mut reaches: BTreeMap<&Uid, Reach<'_>> = deleted
        .into_iter()
        .filter_map(|table| {
            let reach = Reach {
                table,
                columns: BTreeSet::new(),
                tables: BTreeSet::new(),
                named: BTreeSet::new(),
                what: Vec::new(),
            };
            Some((after.table_uid(table)?, reach))
        })
        .collect();
    note_keys(base.schema, &before, &mut reaches);
    note_keys(declared.schema, &after, &mut reaches);
    // The declared side's names are the ones the plan's later steps use; a key
    // only the base holds is dropped, and that step is named.
    note_named_keys(declared.schema, &after, &mut reaches);
    let family = |uid: &Uid| family(uid, [(base, &before), (declared, &after)]);

    for (step, p) in plan.iter().enumerate() {
        match &p.change {
            Change::Column(
                ColumnChange::AddComputedColumn { table, name, .. }
                | ColumnChange::DropComputedColumn { table, name, .. },
            ) => {
                if let Some(uid) = after.table_uid(table) {
                    note_on_named_column(
                        &family(uid),
                        name,
                        format!("recomputes column {}", table.column(name).shown()),
                        &mut reaches,
                    );
                }
            }
            Change::Column(change) => note_column(change, &mut reaches),
            // One partition's own default, or its parent's put back. With
            // neither, the column is left with none, as for any other column.
            Change::Partition(PartitionChange::SetPartitionDefault {
                uid,
                table,
                column,
                to,
                fallback,
                ..
            }) if to.is_some() || fallback.is_some() => note_on_named_column(
                &family(uid),
                column,
                format!(
                    "gives column {} a new default",
                    table.column(column).shown()
                ),
                &mut reaches,
            ),
            // A domain's default is the default of each column of that domain
            // that has none of its own. The half that loosens carries it.
            Change::TypeValue(TypeValueChange::AlterDomain {
                uid,
                from,
                to,
                half: DomainHalf::Loosen,
                ..
            }) if DomainDelta::of(from, to)
                .is_some_and(|delta| matches!(delta.default, Some(Some(_)))) =>
            {
                for (uid, column) in columns_taking_the_default(declared, &after, uid) {
                    note_on_column(
                        uid,
                        format!("gives column {} a new default", column.shown()),
                        &mut reaches,
                    );
                }
            }
            Change::TypeValue(TypeValueChange::EnumRebuild {
                step:
                    pbps_model::EnumRebuildStep::Retype {
                        column_uid, column, ..
                    },
                ..
            }) => note_on_column(
                column_uid,
                format!("retypes column {}", column.shown()),
                &mut reaches,
            ),
            Change::Constraint(ConstraintChange::AddForeignKey {
                table,
                name,
                constraint,
            }) => {
                if let Some(reach) = after
                    .table_uid(&constraint.references_table)
                    .and_then(|uid| reaches.get_mut(uid))
                {
                    reach.note(added_key(table, name));
                }
            }
            Change::Constraint(ConstraintChange::DropForeignKey { table, name }) => {
                // The key the base holds under the identity that has this name
                // at this step: a table dropped and another renamed into its
                // name may each hold a key called `name`.
                let Holder::Tracked(child) = names.holder(table, At::Before(step)) else {
                    continue;
                };
                let referenced = names
                    .table_at(child, At::Start)
                    .and_then(|was| base.schema.tables.get(was))
                    .and_then(|was| was.foreign_keys.get(name))
                    .and_then(|key| before.table_uid(&key.references_table));
                if let Some(reach) = referenced.and_then(|uid| reaches.get_mut(uid)) {
                    reach.note(format!(
                        "drops foreign key {} on {}",
                        name.shown(),
                        table.shown()
                    ));
                }
            }
            // Each way a plan brings a partition into a tree or takes one out:
            // by name, or with the statement that creates or drops it.
            Change::Partition(PartitionChange::AttachPartition {
                uid, table, parent, ..
            }) => note_on_partition(
                &family(uid),
                format!("attaches partition {} to {}", table.shown(), parent.shown()),
                &mut reaches,
            ),
            Change::Partition(PartitionChange::DetachPartition {
                uid, table, parent, ..
            }) => note_on_partition(
                &family(uid),
                format!(
                    "detaches partition {} from {}",
                    table.shown(),
                    parent.shown()
                ),
                &mut reaches,
            ),
            Change::Table(TableChange::CreateTable {
                uid, name, table, ..
            }) => {
                if let Some(of) = &table.partition_of {
                    note_on_partition(
                        &family(uid),
                        format!(
                            "creates partition {} of {}",
                            name.shown(),
                            of.parent.shown()
                        ),
                        &mut reaches,
                    );
                }
            }
            Change::Table(TableChange::DropTable {
                uid,
                name,
                detach_from: Some(parent),
            }) => note_on_partition(
                &family(uid),
                format!("drops partition {} of {}", name.shown(), parent.shown()),
                &mut reaches,
            ),
            Change::Partition(
                PartitionChange::RebuildPartitionedTable(_)
                | PartitionChange::CopyTableRows(_)
                | PartitionChange::AnalyzeTableTree(_)
                | PartitionChange::SetPartitionDefault { .. }
                | PartitionChange::SetPartitionNotNull { .. },
            )
            | Change::Constraint(
                ConstraintChange::SetPrimaryKey { .. }
                | ConstraintChange::AddUnique { .. }
                | ConstraintChange::DropUnique { .. }
                | ConstraintChange::SetExclusion { .. }
                | ConstraintChange::AddCheck { .. }
                | ConstraintChange::DropCheck { .. },
            )
            | Change::TypeValue(_)
            | Change::Table(
                TableChange::DropTable { .. }
                | TableChange::RenameTable { .. }
                | TableChange::RebuildTable { .. },
            )
            | Change::TableProperty(_)
            | Change::Index(_)
            | Change::Policy(_)
            | Change::Row(_)
            | Change::Module(_)
            | Change::Permission(_)
            | Change::Role(_)
            | Change::Type(_)
            | Change::Extension(_)
            | Change::Search(_) => {}
        }
    }
    for p in rebound {
        if let Change::Constraint(ConstraintChange::AddForeignKey {
            table,
            name,
            constraint,
        }) = &p.change
            && let Some(reach) = after
                .table_uid(&constraint.references_table)
                .and_then(|uid| reaches.get_mut(uid))
        {
            reach.note(added_key(table, name));
        }
    }

    reaches
        .into_values()
        .filter(|reach| !reach.what.is_empty())
        .map(|reach| DiffError::DeleteBesideReferenceChange {
            table: reach.table.clone(),
            what: reach.what,
        })
        .collect()
}

fn added_key(table: &TableName, name: &pbps_model::ObjectLocalName) -> String {
    format!("adds foreign key {} on {}", name.shown(), table.shown())
}

/// `name` and the tables it is a partition under, the nearest first.
fn lineage<'a>(schema: &'a Schema, name: &'a TableName) -> Vec<&'a TableName> {
    let mut chain = vec![name];
    let mut at = name;
    while let Some(of) = schema.tables.get(at).and_then(|t| t.partition_of.as_ref()) {
        if chain.contains(&&of.parent) {
            break;
        }
        at = &of.parent;
        chain.push(at);
    }
    chain
}

/// The tables whose keys a change to the table `uid` can meet: itself and the
/// tables it is under, whose keys it holds too, on either side. A sibling is
/// none of these. A table under it has its own step for anything done to it: a
/// partitioned partition is only created and dropped, table by table.
fn family<'a>(uid: &Uid, sides: [(Side<'a>, &IdsIndex<'a>); 2]) -> BTreeSet<&'a Uid> {
    let mut family = BTreeSet::new();
    for (side, ids) in sides {
        if let Some(name) = side.ids.tables.get(uid) {
            family.extend(
                lineage(side.schema, name)
                    .into_iter()
                    .filter_map(|above| ids.table_uid(above)),
            );
        }
    }
    family
}

/// Records the referencing columns and tables of every key `schema` holds into
/// a table of `reaches`.
fn note_keys<'a>(
    schema: &'a Schema,
    ids: &IdsIndex<'a>,
    reaches: &mut BTreeMap<&'a Uid, Reach<'a>>,
) {
    for (name, table) in &schema.tables {
        for key in table.foreign_keys.values() {
            let Some(reach) = ids
                .table_uid(&key.references_table)
                .and_then(|uid| reaches.get_mut(uid))
            else {
                continue;
            };
            reach.tables.extend(ids.table_uid(name));
            // A partition owns no column identity: its columns are those of
            // the table at the top of its tree.
            let chain = lineage(schema, name);
            reach
                .columns
                .extend(key.columns.iter().filter_map(|column| {
                    chain
                        .iter()
                        .find_map(|table| ids.column_uid(&table.column(column)))
                }));
        }
    }
}

/// Records the columns of the same keys by name and declaring table.
fn note_named_keys<'a>(
    schema: &'a Schema,
    ids: &IdsIndex<'a>,
    reaches: &mut BTreeMap<&'a Uid, Reach<'a>>,
) {
    for (name, table) in &schema.tables {
        let Some(holder) = ids.table_uid(name) else {
            continue;
        };
        for key in table.foreign_keys.values() {
            if let Some(reach) = ids
                .table_uid(&key.references_table)
                .and_then(|uid| reaches.get_mut(uid))
            {
                reach
                    .named
                    .extend(key.columns.iter().map(|column| (holder, column)));
            }
        }
    }
}

/// The declared columns whose default is the domain `domain`'s: those of that
/// type itself, not of an array of it, that declare no default of their own.
fn columns_taking_the_default<'a>(
    declared: Side<'a>,
    ids: &IdsIndex<'a>,
    domain: &Uid,
) -> Vec<(&'a Uid, ColumnRef)> {
    let types = TypeResolver::new(declared.ids, declared.ids);
    let mut columns = Vec::new();
    for (name, table) in &declared.schema.tables {
        for (column, spec) in &table.columns {
            let of_domain = !spec.ty.is_array()
                && spec.ty.type_ref().is_some_and(|ty| {
                    matches!(
                        types.resolve(TypeSide::Desired, ty),
                        TypeIdentity::Declared(uid) if uid == domain
                    )
                });
            if of_domain && spec.value_source == ValueSource::None {
                let column = name.column(column);
                if let Some(uid) = ids.column_uid(&column) {
                    columns.push((uid, column));
                }
            }
        }
    }
    columns
}

/// What a column change does to a referencing column, where it does anything to
/// the value the column holds or the name it holds it under.
fn note_column(change: &ColumnChange, reaches: &mut BTreeMap<&Uid, Reach<'_>>) {
    let (uid, what) = match change {
        ColumnChange::RenameColumn {
            uid,
            table,
            from,
            to,
            ..
        } => (
            uid,
            format!(
                "renames column {} to {}",
                table.column(from).shown(),
                to.shown()
            ),
        ),
        // A change of collation alone is this change too.
        ColumnChange::AlterColumnType { uid, column, .. } => {
            (uid, format!("retypes column {}", column.shown()))
        }
        ColumnChange::AlterColumnDefault {
            uid,
            column,
            to: Some(_),
            ..
        } => (
            uid,
            format!("gives column {} a new default", column.shown()),
        ),
        ColumnChange::AlterColumnNumbering {
            uid, column, to, ..
        } if *to != ValueSource::None => (
            uid,
            format!("gives column {} a new default", column.shown()),
        ),
        ColumnChange::AlterColumnExpression { uid, column, .. } => {
            (uid, format!("recomputes column {}", column.shown()))
        }
        ColumnChange::AddColumn {
            uid,
            table,
            name,
            column,
        } if column.value_source != ValueSource::None => (
            uid,
            format!("adds and fills column {}", table.column(name).shown()),
        ),
        ColumnChange::AddColumn { .. }
        | ColumnChange::AlterColumnDefault { .. }
        | ColumnChange::AlterColumnNumbering { .. }
        // A dropped column takes its key with it, and that drop is named.
        | ColumnChange::DropColumn { .. }
        | ColumnChange::AlterColumnNullability { .. }
        | ColumnChange::AddComputedColumn { .. }
        | ColumnChange::DropComputedColumn { .. }
        | ColumnChange::SetColumnDeprecated { .. } => return,
    };
    note_on_column(uid, what, reaches);
}

fn note_on_column(column: &Uid, what: String, reaches: &mut BTreeMap<&Uid, Reach<'_>>) {
    for reach in reaches.values_mut() {
        if reach.columns.contains(column) {
            reach.note(what.clone());
        }
    }
}

/// A change to the column `column` of the tables in `family` alone.
fn note_on_named_column(
    family: &BTreeSet<&Uid>,
    column: &ColumnName,
    what: String,
    reaches: &mut BTreeMap<&Uid, Reach<'_>>,
) {
    for reach in reaches.values_mut() {
        if reach
            .named
            .iter()
            .any(|(holder, name)| *name == column && family.contains(holder))
        {
            reach.note(what.clone());
        }
    }
}

/// A partition brought into or taken out of a tree, where it or a table it
/// shares keys with holds one: the key's copy moves with it.
fn note_on_partition(
    family: &BTreeSet<&Uid>,
    what: String,
    reaches: &mut BTreeMap<&Uid, Reach<'_>>,
) {
    for reach in reaches.values_mut() {
        if family.iter().any(|table| reach.tables.contains(table)) {
            reach.note(what.clone());
        }
    }
}

#[cfg(test)]
mod tests;
