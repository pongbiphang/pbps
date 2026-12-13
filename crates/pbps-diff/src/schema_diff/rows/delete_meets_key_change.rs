//! A plan that deletes rows of a table and also changes what references it
//! is refused (DEC-3439.1).
//!
//! The pre-delete probe counts the rows that reference a deleted row over the
//! keys, columns and partitions as they are stored before the first statement.
//! A key the plan adds, drops or restates, a referencing column it renames,
//! converts or fills, a source of such a column's default it changes, and a
//! partition of a table holding such a key that it brings in or takes out,
//! would make that count an answer about another schema. Refusing the
//! combination once, here, spares every engine's probe from simulating it.
//!
//! A default is asked about by its sources, not its value: which one applies
//! is not computed, so a change to any of them is refused, one that another
//! source overrides included.
//!
//! This is a question about a plan that is applied, so the read-only comparisons
//! (`verify`, `state diff`, `diff --db`) do not ask it: two plans applied one
//! after the other read as one difference there, and it is not a fault.

use super::*;
use pbps_model::plan_names::{At, Holder, PlanNames};
use pbps_model::{ColumnRef, DomainDelta, DomainHalf, IdsIndex, ManagedType, Uid};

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
/// `plan` is the differ's ordered list. `prepared` is the list a resolver makes
/// of it, which is empty without one: the same steps, some split, and a release
/// and a restoration for each default, check or index whose binding changed
/// with its text unchanged. Both are judged by the same rules.
pub(crate) fn refuse_deletes_beside_reference_changes(
    base: Side<'_>,
    declared: Side<'_>,
    plan: &[PlannedChange],
    prepared: &[PlannedChange],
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

    // Only the differ's steps have a place in `plan`'s name history.
    let planned = plan
        .iter()
        .enumerate()
        .map(|(step, p)| (Some(step), &p.change));
    let added = prepared.iter().map(|p| (None, &p.change));
    let mut domains: BTreeSet<&Uid> = BTreeSet::new();
    for (step, change) in planned.chain(added) {
        match change {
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
            // One partition's override of a default, set, changed or removed.
            Change::Partition(PartitionChange::SetPartitionDefault {
                uid, table, column, ..
            }) => note_on_named_column(
                &family(uid),
                column,
                changed_default(&table.column(column)),
                &mut reaches,
            ),
            // A domain's default, set, changed or removed. Its columns are
            // looked for once, after every step is read. The half that loosens
            // carries it.
            Change::TypeValue(TypeValueChange::AlterDomain {
                uid,
                from,
                to,
                half: DomainHalf::Loosen,
                ..
            }) if DomainDelta::of(from, to).is_some_and(|delta| delta.default.is_some()) => {
                domains.insert(uid);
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
                // A key a resolver's list drops is the differ's own, judged at
                // its place, or one it adds again, judged by that add.
                let Some(step) = step else {
                    continue;
                };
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
    if !domains.is_empty() {
        note_domain_defaults(declared, &after, &domains, &mut reaches);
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

fn changed_default(column: &ColumnRef) -> String {
    format!("changes the default of column {}", column.shown())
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

/// Notes each referencing column whose type is one of `domains`. Only those
/// columns are walked: a domain's other columns reach no deleted row.
fn note_domain_defaults(
    declared: Side<'_>,
    ids: &IdsIndex<'_>,
    domains: &BTreeSet<&Uid>,
    reaches: &mut BTreeMap<&Uid, Reach<'_>>,
) {
    let referencing: BTreeSet<&Uid> = reaches
        .values()
        .flat_map(|reach| reach.columns.iter().copied())
        .collect();
    for uid in referencing {
        let Some(column) = declared.ids.columns.get(uid) else {
            continue;
        };
        let Some(spec) = declared
            .schema
            .tables
            .get(&column.table)
            .and_then(|table| table.columns.get(&column.name))
        else {
            continue;
        };
        if of_domain(declared.schema, ids, &spec.ty, domains) {
            note_on_column(uid, changed_default(column), reaches);
        }
    }
}

/// Whether `ty` is one of `domains`, itself or through the domains it is built
/// on. An array takes no default from its element type.
fn of_domain(
    declared: &Schema,
    ids: &IdsIndex<'_>,
    ty: &ColumnType,
    domains: &BTreeSet<&Uid>,
) -> bool {
    let mut next = Some(ty);
    // A chain longer than the types there are repeats one.
    for _ in 0..=declared.types.len() {
        let Some(name) = next
            .filter(|ty| !ty.is_array())
            .and_then(ColumnType::type_ref)
        else {
            return false;
        };
        if ids.type_uid(name).is_some_and(|uid| domains.contains(uid)) {
            return true;
        }
        next = match declared.types.get(name) {
            Some(ManagedType::Domain { base, .. }) => Some(base),
            Some(ManagedType::Enum { .. }) | None => None,
        };
    }
    false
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
        ColumnChange::AlterColumnDefault { uid, column, .. }
        | ColumnChange::AlterColumnNumbering { uid, column, .. } => (uid, changed_default(column)),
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
