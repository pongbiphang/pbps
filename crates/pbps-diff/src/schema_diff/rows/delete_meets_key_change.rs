//! A plan that deletes rows of a table and also changes the schema of what
//! references it is refused (DEC-3439.1).
//!
//! The pre-delete probe counts the rows that reference a deleted row over the
//! schema as it is stored before the first statement. The rule asks what a step
//! acts on, not what it does: a list of the ways a step can change which rows
//! reference another is never complete. It refuses more than it must, on
//! purpose.
//!
//! This is a question about a plan that is applied, so the read-only comparisons
//! (`verify`, `state diff`, `diff --db`) do not ask it: two plans applied one
//! after the other read as one difference there, and it is not a fault.

use super::*;
use pbps_model::{ObjectLocalName, TypeRef, Uid};

/// Each name, to the deleted tables whose reference family it is in, and why.
type Members<'a, N> = BTreeMap<&'a N, BTreeMap<&'a TableName, String>>;

/// The reference families of the deleted tables: the tables holding a key into
/// one, every table of their partition trees, and the types their columns use,
/// on either side. Each is held under every name it has on either side, so a
/// rename hides nothing.
#[derive(Default)]
struct Families<'a> {
    tables: Members<'a, TableName>,
    types: Members<'a, TypeRef>,
}

/// The other name each name of one side goes by, followed by identity.
struct Renames<'a, N>(BTreeMap<&'a N, &'a N>);

impl<'a, N: Ord> Renames<'a, N> {
    fn of(side: &'a BTreeMap<Uid, N>, other: &'a BTreeMap<Uid, N>) -> Self {
        Renames(
            side.iter()
                .filter_map(|(uid, name)| Some((name, other.get(uid)?)))
                .collect(),
        )
    }

    /// `name` and the name the other side knows it by.
    fn both(&self, name: &'a N) -> impl Iterator<Item = &'a N> + use<'a, '_, N> {
        std::iter::once(name).chain(self.0.get(name).copied())
    }
}

/// One side of the comparison, with what a family is read from.
struct Half<'a> {
    schema: &'a Schema,
    tables: Renames<'a, TableName>,
    types: Renames<'a, TypeRef>,
    partitions: BTreeMap<&'a TableName, Vec<&'a TableName>>,
}

impl<'a> Half<'a> {
    fn of(side: Side<'a>, other: Side<'a>) -> Self {
        let mut partitions: BTreeMap<&TableName, Vec<&TableName>> = BTreeMap::new();
        for (name, table) in &side.schema.tables {
            if let Some(of) = &table.partition_of {
                partitions.entry(&of.parent).or_default().push(name);
            }
        }
        Half {
            schema: side.schema,
            tables: Renames::of(&side.ids.tables, &other.ids.tables),
            types: Renames::of(&side.ids.types, &other.ids.types),
            partitions,
        }
    }

    /// Every table of the partition tree `name` is in: the root and all under it.
    fn tree(&self, name: &'a TableName) -> Vec<&'a TableName> {
        let mut root = name;
        let mut above = BTreeSet::from([name]);
        while let Some(of) = (self.schema.tables.get(root)).and_then(|t| t.partition_of.as_ref())
            && above.insert(&of.parent)
        {
            root = &of.parent;
        }
        let mut tree = vec![root];
        let mut seen = BTreeSet::from([root]);
        let mut next = 0;
        while let Some(&at) = tree.get(next) {
            next += 1;
            let under = self.partitions.get(at).into_iter().flatten();
            tree.extend(under.copied().filter(|name| seen.insert(name)));
        }
        tree
    }
}

impl<'a> Families<'a> {
    /// One pass over both schemas' keys and partition parents, then the names.
    fn of(base: Side<'a>, declared: Side<'a>, deleted: &BTreeSet<&'a TableName>) -> Self {
        let halves = [Half::of(base, declared), Half::of(declared, base)];
        // A deleted table goes by its declared name in the plan, and by the
        // name the base side gives it in the base schema's keys.
        let mut was: BTreeMap<&TableName, &TableName> = BTreeMap::new();
        for &table in deleted {
            was.insert(
                halves[1].tables.0.get(table).copied().unwrap_or(table),
                table,
            );
        }
        let now = deleted.iter().map(|&table| (table, table)).collect();

        let mut holders: Vec<(&TableName, &TableName, &ObjectLocalName, usize)> = Vec::new();
        for (side, (half, into)) in halves.iter().zip([&was, &now]).enumerate() {
            for (name, table) in &half.schema.tables {
                for (key, held) in &table.foreign_keys {
                    if let Some(&deleted) = into.get(&held.references_table) {
                        holders.push((deleted, name, key, side));
                    }
                }
            }
        }

        let mut families = Families::default();
        // A table holding a key says so itself, before any tree names it.
        for &(deleted, name, key, side) in &holders {
            let why = format!("{} holds {}", name.shown(), key_into(key, deleted));
            for name in halves[side].tables.both(name) {
                let why_of = families.tables.entry(name).or_default();
                why_of.entry(deleted).or_insert_with(|| why.clone());
            }
        }
        let mut walked = BTreeSet::new();
        for &(deleted, holder, key, side) in &holders {
            for name in halves[side].tables.both(holder) {
                for half in &halves {
                    if !half.schema.tables.contains_key(name) {
                        continue;
                    }
                    let tree = half.tree(name);
                    // The root names the tree: one walk for each deleted table.
                    if !walked.insert((deleted, tree[0], std::ptr::from_ref(half.schema))) {
                        continue;
                    }
                    for member in tree {
                        for member in half.tables.both(member) {
                            let why_of = families.tables.entry(member).or_default();
                            why_of.entry(deleted).or_insert_with(|| {
                                format!(
                                    "{} is in the partition tree of {}, which holds {}",
                                    member.shown(),
                                    holder.shown(),
                                    key_into(key, deleted)
                                )
                            });
                        }
                    }
                }
            }
        }
        families.note_types(&halves);
        families
    }

    /// The types the family tables' columns use, and the types those are built
    /// on.
    fn note_types(&mut self, halves: &[Half<'a>; 2]) {
        for (&name, why_of) in &self.tables {
            for half in halves {
                let Some((name, table)) = half.schema.tables.get_key_value(name) else {
                    continue;
                };
                for (column, spec) in &table.columns {
                    let mut next = spec.ty.type_ref();
                    let mut chain = BTreeSet::new();
                    while let Some(ty) = next.filter(|ty| chain.insert(*ty)) {
                        for ty_name in half.types.both(ty) {
                            let used = self.types.entry(ty_name).or_default();
                            for &deleted in why_of.keys() {
                                used.entry(deleted).or_insert_with(|| {
                                    format!(
                                        "{} is a type used by column {}",
                                        ty_name.shown(),
                                        name.column(column).shown()
                                    )
                                });
                            }
                        }
                        next = match half.schema.types.get(ty) {
                            Some(pbps_model::ManagedType::Domain { base, .. }) => base.type_ref(),
                            Some(pbps_model::ManagedType::Enum { .. }) | None => None,
                        };
                    }
                }
            }
        }
    }
}

fn key_into(key: &ObjectLocalName, table: &TableName) -> String {
    format!("foreign key {} into {}", key.shown(), table.shown())
}

/// One refusal per table `plan` deletes rows of and changes the references to.
///
/// Ask it once, of the finished list: the plan as it will run. The differ is not
/// the last to add steps (a release and a restoration around a rebuilt module
/// or a rebound default come later), and a list asked before them is not the
/// plan.
pub fn refuse_deletes_beside_reference_changes(
    base: Side<'_>,
    declared: Side<'_>,
    plan: &[PlannedChange],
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
    // Built at the first schema step: a plan of row changes reads neither
    // schema.
    let mut families = None;
    let mut refused: BTreeMap<&TableName, Vec<String>> = BTreeMap::new();
    for p in plan {
        if matches!(p.change, Change::Row(_)) {
            continue;
        }
        let families = families.get_or_insert_with(|| Families::of(base, declared, &deleted));
        let mut why_of: BTreeMap<&TableName, String> = BTreeMap::new();
        // A key into a deleted table, whoever takes it.
        if let Change::Constraint(ConstraintChange::AddForeignKey {
            name, constraint, ..
        }) = &p.change
            && let Some(&into) = deleted.get(&constraint.references_table)
        {
            why_of.insert(into, format!("it is {}", key_into(name, into)));
        }
        let of_table = p.change.table().and_then(|name| families.tables.get(name));
        let of_type = type_of(&p.change).and_then(|name| families.types.get(name));
        for (&deleted, why) in of_table.into_iter().chain(of_type).flatten() {
            why_of.entry(deleted).or_insert_with(|| why.clone());
        }
        for (deleted, why) in why_of {
            // The table as the plan borrows it, not as the families do.
            let what = refused.entry(deleted).or_default();
            let step = format!("{} ({why})", step(&p.change));
            if !what.contains(&step) {
                what.push(step);
            }
        }
    }
    refused
        .into_iter()
        .map(|(table, what)| DiffError::DeleteBesideReferenceChange {
            table: table.clone(),
            what,
        })
        .collect()
}

/// The type a step acts on, where it acts on one.
fn type_of(change: &Change) -> Option<&TypeRef> {
    match change {
        Change::TypeValue(
            TypeValueChange::AddEnumValue { name, .. }
            | TypeValueChange::RenameEnumValue { name, .. }
            | TypeValueChange::AlterDomain { name, .. }
            | TypeValueChange::EnumRebuild { name, .. },
        )
        | Change::Type(
            TypeChange::CreateType { name, .. }
            | TypeChange::DropType { name, .. }
            | TypeChange::RenameType { from: name, .. },
        ) => Some(name),
        Change::TableProperty(TablePropertyChange::SetComment { target, .. }) => target.type_name(),
        Change::Table(_)
        | Change::TableProperty(_)
        | Change::Partition(_)
        | Change::Column(_)
        | Change::Constraint(_)
        | Change::Index(_)
        | Change::Policy(_)
        | Change::Row(_)
        | Change::Module(_)
        | Change::Permission(_)
        | Change::Role(_)
        | Change::Extension(_)
        | Change::Search(_) => None,
    }
}

/// What a step does, in words, for the refusal to name it by.
fn step(change: &Change) -> String {
    let subject = match change.table() {
        Some(table) => table.shown().to_string(),
        None => pbps_model::escape::Escaped(&change.subject()).to_string(),
    };
    let column = match change {
        Change::Column(
            ColumnChange::AddColumn { table, name, .. }
            | ColumnChange::RenameColumn {
                table, from: name, ..
            },
        ) => Some(table.column(name)),
        Change::Column(
            ColumnChange::AddComputedColumn { table, name, .. }
            | ColumnChange::DropComputedColumn { table, name, .. },
        ) => Some(table.column(name)),
        Change::Column(
            ColumnChange::DropColumn { column, .. }
            | ColumnChange::AlterColumnType { column, .. }
            | ColumnChange::AlterColumnNullability { column, .. }
            | ColumnChange::AlterColumnDefault { column, .. }
            | ColumnChange::AlterColumnExpression { column, .. }
            | ColumnChange::AlterColumnNumbering { column, .. }
            | ColumnChange::SetColumnDeprecated { column, .. },
        )
        | Change::TypeValue(TypeValueChange::EnumRebuild {
            step: pbps_model::EnumRebuildStep::Retype { column, .. },
            ..
        }) => Some(column.clone()),
        Change::Partition(
            PartitionChange::SetPartitionDefault { table, column, .. }
            | PartitionChange::SetPartitionNotNull { table, column, .. },
        ) => Some(table.column(column)),
        Change::Table(_)
        | Change::TableProperty(_)
        | Change::Partition(_)
        | Change::Constraint(_)
        | Change::Index(_)
        | Change::Policy(_)
        | Change::Row(_)
        | Change::Module(_)
        | Change::Permission(_)
        | Change::TypeValue(_)
        | Change::Role(_)
        | Change::Type(_)
        | Change::Extension(_)
        | Change::Search(_) => None,
    };
    if let Some(column) = column {
        return format!("changes column {}", column.shown());
    }
    match change {
        Change::Table(TableChange::CreateTable { .. }) => format!("creates {subject}"),
        Change::Table(TableChange::DropTable { .. }) => format!("drops {subject}"),
        Change::Table(TableChange::RenameTable { to, .. }) => {
            format!("renames {subject} to {}", to.shown())
        }
        Change::Table(TableChange::RebuildTable { .. }) => format!("rebuilds {subject}"),
        Change::Partition(PartitionChange::AttachPartition { parent, .. }) => {
            format!("attaches partition {subject} to {}", parent.shown())
        }
        Change::Partition(PartitionChange::DetachPartition { parent, .. }) => {
            format!("detaches partition {subject} from {}", parent.shown())
        }
        Change::Constraint(ConstraintChange::AddForeignKey { name, .. }) => {
            format!("adds foreign key {} on {subject}", name.shown())
        }
        Change::Constraint(ConstraintChange::DropForeignKey { name, .. }) => {
            format!("drops foreign key {} on {subject}", name.shown())
        }
        Change::Constraint(_) => format!("changes a constraint of {subject}"),
        Change::Index(_) => format!("changes an index of {subject}"),
        Change::Policy(_) => format!("changes row security of {subject}"),
        Change::TypeValue(_) | Change::Type(_) => format!("changes type {subject}"),
        Change::TableProperty(_)
        | Change::Partition(_)
        | Change::Column(_)
        | Change::Row(_)
        | Change::Module(_)
        | Change::Permission(_)
        | Change::Role(_)
        | Change::Extension(_)
        | Change::Search(_) => format!("changes {subject}"),
    }
}

#[cfg(test)]
mod tests;
