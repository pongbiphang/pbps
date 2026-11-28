//! What the engine keeps on partitions for the indexes and constraints a plan
//! adds, found in the catalog it left (DEC-3079.1).

use pbps_model::resolver::{ObjectIdentity, ObjectOwnership, Surface};
use pbps_model::{
    Change, ChangeSet, ConstraintChange, IndexChange, ObjectLocalName, Schema, TableName,
};
use std::collections::BTreeSet;

/// What one change of a plan adds to a table that the engine copies to the
/// table's partitions.
enum Addition<'a> {
    /// An index, or an exclusion constraint, which the declarations give a
    /// surface of its own.
    Own(Surface),
    /// A unique constraint or primary key, whose records are the table's. No
    /// name is a primary key the engine names.
    Key(&'a TableName, Option<&'a ObjectLocalName>),
}

#[allow(clippy::wildcard_enum_match_arm)]
fn addition(change: &Change) -> Option<Addition<'_>> {
    match change {
        Change::Index(IndexChange::AddIndex { table, name, .. })
        | Change::Constraint(ConstraintChange::SetExclusion {
            table,
            name,
            to: Some(_),
            ..
        }) => Some(Addition::Own(Surface::Index {
            table: table.clone(),
            name: name.clone(),
        })),
        Change::Constraint(ConstraintChange::AddUnique { table, name, .. }) => {
            Some(Addition::Key(table, Some(name)))
        }
        Change::Constraint(ConstraintChange::SetPrimaryKey {
            table,
            to: Some(key),
            ..
        }) => Some(Addition::Key(table, key.name.as_ref())),
        _ => None,
    }
}

impl Addition<'_> {
    /// Whether `object` is a record of what this adds, on the table the plan
    /// adds it to. `indexed` holds each constraint with an index of its own.
    fn holds(
        &self,
        object: &ObjectIdentity,
        ownership: &ObjectOwnership,
        schema: &Schema,
        indexed: &BTreeSet<&ObjectIdentity>,
    ) -> bool {
        let ObjectOwnership::Surface(owner) = ownership else {
            return false;
        };
        match self {
            Self::Own(added) => owner == added,
            Self::Key(table, name) => {
                object.class == "pg_constraint"
                    && matches!(owner, Surface::Table(on) if on == *table)
                    && match name {
                        Some(name) => object.name == [name.raw()],
                        // Of the table's constraints with an index, the
                        // declarations name every one but this.
                        None => {
                            indexed.contains(object)
                                && schema.tables.get(*table).is_some_and(|declared| {
                                    !declared
                                        .unique
                                        .keys()
                                        .any(|unique| object.name == [unique.raw()])
                                })
                        }
                    }
            }
        }
    }
}

/// The records of every copy of an index or constraint `changes` adds, among
/// `records` as apply's closing read found them: the copy and the rows that
/// describe it. `schema` is the declarations after the plan.
///
/// The engine names a copy from what its partition holds when it makes it, so
/// the target and the scratch can name it differently and the seal cannot list
/// it. The `P` dependency says what a copy is a copy of, whether the engine
/// built it or took an index the partition had. An internal dependency on a
/// copy names a part of it, as a copied key's index and a copied deferrable
/// constraint's trigger are. Nothing is read from a name the engine chose, and
/// a copy of anything the plan does not add is not one of these.
///
/// Ownership is not decided here: the closing check admits one of these only
/// where a declared table is proved to own it.
pub fn copies_of_additions<'a>(
    records: impl IntoIterator<Item = (&'a ObjectIdentity, &'a ObjectOwnership)>,
    changes: &ChangeSet,
    schema: &Schema,
) -> BTreeSet<ObjectIdentity> {
    let records: Vec<_> = records.into_iter().collect();
    let ties: Vec<_> = records
        .iter()
        .filter(|(object, _)| object.class == "pg_depend")
        .filter_map(
            |(object, _)| match (object.name.as_slice(), object.signature.as_slice()) {
                ([kind], [made, maker]) => Some((kind.as_str(), made, maker)),
                _ => None,
            },
        )
        .collect();
    let made_by = |kind: &str, makers: &BTreeSet<&'a ObjectIdentity>| -> Vec<_> {
        ties.iter()
            .filter(|(tie, _, maker)| *tie == kind && makers.contains(maker))
            .map(|(_, made, _)| *made)
            .collect()
    };
    let indexed: BTreeSet<_> = ties
        .iter()
        .filter(|(kind, made, _)| *kind == "i" && made.class == "pg_class")
        .map(|(_, _, maker)| *maker)
        .collect();
    let additions: Vec<_> = changes
        .changes
        .iter()
        .filter_map(|step| addition(&step.change))
        .collect();
    // What the plan itself adds to the table: a key's constraint, whose copies
    // hold their own indexes, or an index's or exclusion's records.
    let roots: BTreeSet<&ObjectIdentity> = records
        .iter()
        .filter(|(object, ownership)| {
            additions
                .iter()
                .any(|added| added.holds(object, ownership, schema, &indexed))
        })
        .map(|(object, _)| *object)
        .collect();
    // A partitioned table pbps holds has no partitioned partition (DEC-1170.1),
    // so each copy depends on the parent's own object.
    let mut copies: BTreeSet<_> = made_by("P", &roots).into_iter().collect();
    copies.extend(made_by("i", &copies));
    // An attribute, a `pg_index` row, a dependency or an inheritance row is
    // named by what it describes.
    records
        .iter()
        .map(|(object, _)| *object)
        .filter(|object| {
            copies.contains(object)
                || object
                    .signature
                    .first()
                    .is_some_and(|subject| copies.contains(subject))
        })
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests;
