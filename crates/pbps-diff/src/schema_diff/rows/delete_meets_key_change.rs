//! A plan that deletes rows of a table and also changes what references it
//! is refused (DEC-3439.1).
//!
//! The pre-delete probe counts the rows that reference a deleted row over the
//! keys and columns as they are stored before the first statement. A key the
//! plan adds, drops or restates, and a referencing column it renames, converts
//! or fills, would make that count an answer about another schema. Refusing the
//! combination once, here, spares every engine's probe from simulating it.
//!
//! This is a question about a plan that is applied, so the read-only comparisons
//! (`verify`, `state diff`, `diff --db`) do not ask it: two plans applied one
//! after the other read as one difference there, and it is not a fault.

use super::*;
use pbps_model::plan_names::{At, Holder, PlanNames};
use pbps_model::{IdsIndex, Uid};

/// What reaches the rows of one table a plan deletes from.
struct Reach<'a> {
    table: &'a TableName,
    /// The referencing columns of every foreign key into it, on either side.
    columns: BTreeSet<&'a Uid>,
    /// The tables those keys are declared on.
    tables: BTreeSet<&'a Uid>,
    /// The changes to them, in plan order.
    what: Vec<String>,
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
                what: Vec::new(),
            };
            Some((after.table_uid(table)?, reach))
        })
        .collect();
    note_keys(base.schema, &before, &mut reaches);
    note_keys(declared.schema, &after, &mut reaches);

    for (step, p) in plan.iter().enumerate() {
        match &p.change {
            Change::Column(change) => note_column(change, &mut reaches),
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
                    reach.what.push(added_key(table, name));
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
                    reach.what.push(format!(
                        "drops foreign key {} on {}",
                        name.shown(),
                        table.shown()
                    ));
                }
            }
            Change::Partition(PartitionChange::AttachPartition {
                uid, table, parent, ..
            }) => note_on_partition(
                [Some(uid), after.table_uid(parent)],
                format!("attaches partition {} to {}", table.shown(), parent.shown()),
                &mut reaches,
            ),
            Change::Partition(PartitionChange::DetachPartition {
                uid, table, parent, ..
            }) => note_on_partition(
                [Some(uid), after.table_uid(parent)],
                format!(
                    "detaches partition {} from {}",
                    table.shown(),
                    parent.shown()
                ),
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
            | Change::Table(_)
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
            let what = added_key(table, name);
            if !reach.what.contains(&what) {
                reach.what.push(what);
            }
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

/// Records the referencing columns and tables of every key `schema` holds into
/// a table of `reaches`.
fn note_keys<'a>(schema: &Schema, ids: &IdsIndex<'a>, reaches: &mut BTreeMap<&'a Uid, Reach<'a>>) {
    for (name, table) in &schema.tables {
        for key in table.foreign_keys.values() {
            let Some(reach) = ids
                .table_uid(&key.references_table)
                .and_then(|uid| reaches.get_mut(uid))
            else {
                continue;
            };
            reach.tables.extend(ids.table_uid(name));
            // A partition owns no column identity: its columns are its
            // parent's.
            let owner = table.partition_of.as_ref().map(|of| &of.parent);
            reach
                .columns
                .extend(key.columns.iter().filter_map(|column| {
                    ids.column_uid(&name.column(column))
                        .or_else(|| ids.column_uid(&owner?.column(column)))
                }));
        }
    }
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
            reach.what.push(what.clone());
        }
    }
}

/// An attach or a detach of a table holding a key, or of a partition under a
/// parent holding one, whose clone moves with it.
fn note_on_partition(
    tables: [Option<&Uid>; 2],
    what: String,
    reaches: &mut BTreeMap<&Uid, Reach<'_>>,
) {
    for reach in reaches.values_mut() {
        if tables
            .iter()
            .flatten()
            .any(|table| reach.tables.contains(table))
        {
            reach.what.push(what.clone());
        }
    }
}

#[cfg(test)]
mod tests;
