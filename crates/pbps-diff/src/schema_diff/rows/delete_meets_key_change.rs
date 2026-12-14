//! A plan that deletes rows of a table and also changes the schema of what
//! references it is refused (DEC-3439.1).
//!
//! The pre-delete probe counts the rows that reference a deleted row over the
//! schema as it is stored before the first statement. The rule asks what a step
//! acts on, not what it does: a list of the ways a step can change which rows
//! reference another is never complete. It refuses more than it must, on
//! purpose.
//!
//! A key names its parent as it was written, and a target may read two
//! spellings as one table. A connected plan asks it which
//! ([`delete_refusal_names`]); offline, names are compared as written.
//!
//! This is a question about a plan that is applied, so the read-only comparisons
//! (`verify`, `state diff`, `diff --db`) do not ask it: two plans applied one
//! after the other read as one difference there, and it is not a fault.

use super::*;
use pbps_model::{ObjectLocalName, TypeRef, Uid};
use std::borrow::Cow;

/// How many refused steps a refusal spells out before it counts the rest.
const SHOWN: usize = 5;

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
    /// `now` is each name the declared side may write for a deleted table.
    fn of(
        base: Side<'a>,
        declared: Side<'a>,
        now: &Deleted<'a>,
        alike: &'a [(TableName, TableName)],
    ) -> Self {
        let halves = [Half::of(base, declared), Half::of(declared, base)];
        // A deleted table goes by its declared name in the plan, and by the
        // name the base side gives it in the base schema's keys.
        let mut was: Deleted = now
            .values()
            .map(|&table| {
                let held = halves[1].tables.0.get(table).copied().unwrap_or(table);
                (held, table)
            })
            .collect();
        also_spelled(&mut was, alike);

        let mut holders: Vec<(&TableName, &TableName, &ObjectLocalName, usize)> = Vec::new();
        for (side, (half, into)) in halves.iter().zip([&was, now]).enumerate() {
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
        // Every member of a tree already walked: asked before anything is
        // enumerated, so the walks are linear in the trees however many of
        // their tables hold a key.
        let mut walked = BTreeSet::new();
        for &(deleted, holder, key, side) in &holders {
            for name in halves[side].tables.both(holder) {
                for (at, half) in halves.iter().enumerate() {
                    if !half.schema.tables.contains_key(name)
                        || walked.contains(&(deleted, at, name))
                    {
                        continue;
                    }
                    for member in half.tree(name) {
                        walked.insert((deleted, at, member));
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

/// Each name that stands for a deleted table, to the table's name in the plan.
type Deleted<'a> = BTreeMap<&'a TableName, &'a TableName>;

/// Adds to `names` the other spellings the target reads as one of them. `alike`
/// pairs every two spellings it reads as one name, so one pass finds them all.
fn also_spelled<'a>(names: &mut Deleted<'a>, alike: &'a [(TableName, TableName)]) {
    for (a, b) in alike {
        for (one, other) in [(a, b), (b, a)] {
            if let Some(&table) = names.get(one) {
                names.entry(other).or_insert(table);
            }
        }
    }
}

/// Whether the rule can refuse `change` beside a delete at all: it is no row
/// change, and it is on a table or a type. An added key is one on its table.
fn is_schema_step(change: &Change) -> bool {
    !matches!(change, Change::Row(_)) && (change.table().is_some() || type_of(change).is_some())
}

/// The tables the rule has a question about: `plan` deletes rows of them and
/// holds a schema step. Where there are none, nothing is read, rendered or
/// asked for the rule.
fn questioned_tables(plan: &[PlannedChange]) -> BTreeSet<&TableName> {
    if !plan.iter().any(|p| is_schema_step(&p.change)) {
        return BTreeSet::new();
    }
    plan.iter()
        .filter_map(|p| {
            if let Change::Row(RowChange::DeleteRow { table, .. }) = &p.change {
                Some(table)
            } else {
                None
            }
        })
        .collect()
}

/// The key a step adds, and the name it writes for its parent.
fn added_key(change: &Change) -> Option<(&ObjectLocalName, &TableName)> {
    if let Change::Constraint(ConstraintChange::AddForeignKey {
        name, constraint, ..
    }) = change
    {
        Some((name, &constraint.references_table))
    } else {
        None
    }
}

/// The names a connected plan asks its target about, so that the refusal below
/// follows a key that spells a deleted table another way: the deleted tables,
/// under both sides' names, and each parent a key writes that is no declared
/// table's name. Empty when there is nothing to ask.
pub fn delete_refusal_names(
    base: Side<'_>,
    declared: Side<'_>,
    plan: &[PlannedChange],
) -> Vec<TableName> {
    let deleted = questioned_tables(plan);
    if deleted.is_empty() {
        return Vec::new();
    }
    let held = [base.schema, declared.schema]
        .into_iter()
        .flat_map(|schema| schema.tables.values())
        .flat_map(|table| table.foreign_keys.values())
        .map(|key| &key.references_table);
    let added = plan.iter().filter_map(|p| Some(added_key(&p.change)?.1));
    let other: BTreeSet<&TableName> = held
        .chain(added)
        .filter(|name| !declared.schema.tables.contains_key(name))
        .collect();
    if other.is_empty() {
        return Vec::new();
    }
    let was = Renames::of(&declared.ids.tables, &base.ids.tables);
    let names: BTreeSet<&TableName> = deleted
        .iter()
        .flat_map(|&table| was.both(table))
        .chain(other)
        .collect();
    names.into_iter().cloned().collect()
}

/// One refusal per table `plan` deletes rows of and changes the references to.
///
/// Ask it once, of the finished list: the plan as it will run. The differ is not
/// the last to add steps (a release and a restoration around a rebuilt module
/// or a rebound default come later), and a list asked before them is not the
/// plan.
///
/// `alike` pairs the spellings the target reads as one table name, among
/// [`delete_refusal_names`]; a plan with no target passes none. `listed` is the
/// line the plan lists a step by, which names what it does and to what. The
/// refusal names each step it refuses by that line.
pub fn refuse_deletes_beside_reference_changes(
    base: Side<'_>,
    declared: Side<'_>,
    plan: &[PlannedChange],
    alike: &[(TableName, TableName)],
    listed: &dyn Fn(&PlannedChange) -> String,
) -> Vec<DiffError> {
    let deleted = questioned_tables(plan);
    if deleted.is_empty() {
        return Vec::new();
    }
    let mut now: Deleted = deleted.iter().map(|&table| (table, table)).collect();
    also_spelled(&mut now, alike);
    let families = Families::of(base, declared, &now, alike);
    // For each table, the steps it names and how many it only counts.
    let mut refused: BTreeMap<&TableName, (Vec<String>, usize)> = BTreeMap::new();
    for p in plan.iter().filter(|p| is_schema_step(&p.change)) {
        let mut why_of: BTreeMap<&TableName, Cow<str>> = BTreeMap::new();
        // A key into a deleted table, whoever takes it.
        if let Some((key, parent)) = added_key(&p.change)
            && let Some(&into) = now.get(parent)
        {
            why_of.insert(into, format!("it is {}", key_into(key, into)).into());
        }
        let of_table = p.change.table().and_then(|name| families.tables.get(name));
        let of_type = type_of(&p.change).and_then(|name| families.types.get(name));
        for (&deleted, why) in of_table.into_iter().chain(of_type).flatten() {
            why_of.entry(deleted).or_insert_with(|| why.as_str().into());
        }
        // Rendered at most once, and only for a table that will show it.
        let mut line = None;
        for (deleted, why) in why_of {
            let (what, more) = refused.entry(deleted).or_default();
            if what.len() == SHOWN {
                *more += 1;
                continue;
            }
            // The plan lists a table's step under the table, so the line
            // itself need not name it.
            let line = line.get_or_insert_with(|| match p.change.table() {
                Some(table) => format!("{}: {}", table.shown(), listed(p)),
                None => listed(p),
            });
            what.push(format!("{line} ({why})"));
        }
    }
    refused
        .into_iter()
        .map(|(table, (mut what, more))| {
            if more > 0 {
                what.push(format!("and {more} more"));
            }
            DiffError::DeleteBesideReferenceChange {
                table: table.clone(),
                what,
            }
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

#[cfg(test)]
mod tests;
