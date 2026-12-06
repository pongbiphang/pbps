//! `COMMENT ON` for a declared `description` (#2729, DEC-2729.1, DEC-2729.2).
//!
//! **Managed only where declared.** An object with no `description` key has no
//! comment this tool compares, changes or removes; `description: ""` is managed as "no
//! comment" (the engine stores an empty comment as none, measured on 16 and 18), so it is
//! compared as `None` and planned as `IS NULL`.
//!
//! One pass over the declared tables and types, after every other pass has made its
//! changes: an object the plan creates, a column it adds, or a part or domain check it
//! adds again has no comment to compare with, so its declared text is written after the
//! create (the drop and create of a column, a rebuilt index or type and a replaced table
//! are these). Anything else is compared with what the base holds, under the object's uid,
//! so a rename keeps its comment and a rename beside an edit plans only the edit, under
//! the final name. A drop plans nothing: it takes the comment with it.

use crate::schema_diff::Side;
use pbps_model::ColumnChange;
use pbps_model::ConstraintChange;
use pbps_model::IdsIndex;
use pbps_model::IndexChange;
use pbps_model::IndexPart;
use pbps_model::PartitionChange;
use pbps_model::TableChange;
use pbps_model::TablePropertyChange;
use pbps_model::TypeChange;
use pbps_model::TypeValueChange;
use pbps_model::{
    Change, CommentTarget, DomainDelta, DomainHalf, EnumRebuildStep, ManagedType, ObjectLocalName,
    Part, Schema, Table, TableName, Text, TypeDescriptions, Uid,
};
use std::collections::BTreeSet;

/// What a description says about the comment, once the engine's reading is applied: an
/// empty text is no comment at all.
fn comment(description: Option<&Text>) -> Option<&Text> {
    description.filter(|text| !text.is_empty())
}

/// Whether `declared` asks for a comment `held` does not have, on a table whose
/// shape is the same on both sides: what a plan would write on it. One nothing
/// declares asks for nothing.
pub(crate) fn pending(held: &Table, declared: &Table) -> bool {
    let differs =
        |want: Option<&Text>, have: Option<&Text>| want.is_some() && comment(want) != comment(have);
    differs(declared.description.as_ref(), held.description.as_ref())
        || declared.commented_parts().any(|(part, name)| {
            differs(
                declared.part_descriptions.get(part, name),
                held.part_descriptions.get(part, name),
            )
        })
        || declared.columns.iter().any(|(name, column)| {
            let have = held.columns.get(name).and_then(|c| c.description.as_ref());
            differs(column.description.as_ref(), have)
        })
}

/// Whether the declarations ask for a type or domain check comment `held` lacks (DEC-2729.4).
pub(crate) fn pending_on_types(held: &Schema, declared: &Schema) -> bool {
    declared.type_descriptions.iter().any(|(name, want)| {
        let have = held
            .type_descriptions
            .get(name)
            .cloned()
            .unwrap_or_default();
        let differs = |w: Option<&Text>, h: Option<&Text>| w.is_some() && comment(w) != comment(h);
        differs(want.description.as_ref(), have.description.as_ref())
            || want
                .checks
                .iter()
                .any(|(c, w)| differs(Some(w), have.checks.get(c)))
    })
}

/// The part a change creates that can hold a comment, as its table and the kind
/// and name [`pbps_model::PartDescriptions`] keys it by.
// The complement creates no part that holds a comment.
#[allow(clippy::wildcard_enum_match_arm)]
pub(crate) fn added_part(change: &Change) -> Option<(&TableName, Part, Option<&ObjectLocalName>)> {
    Some(match change {
        // A table rebuild's build of a partitioned parent's index or key.
        Change::Index(IndexChange::BuildPartitionedIndex(build)) => {
            let (part, name) = match build.part() {
                IndexPart::PrimaryKey => (Part::PrimaryKey, None),
                IndexPart::Unique(_) => (Part::Unique, Some(&build.name)),
                IndexPart::Index(_) => (Part::Index, Some(&build.name)),
                IndexPart::Exclusion(_) => (Part::Exclusion, Some(&build.name)),
            };
            (&build.parent.name, part, name)
        }
        Change::Index(IndexChange::AddIndex { table, name, .. }) => {
            (table, Part::Index, Some(name))
        }
        Change::Constraint(ConstraintChange::SetPrimaryKey {
            table, to: Some(_), ..
        }) => (table, Part::PrimaryKey, None),
        Change::Constraint(ConstraintChange::AddUnique { table, name, .. }) => {
            (table, Part::Unique, Some(name))
        }
        Change::Constraint(ConstraintChange::AddForeignKey { table, name, .. }) => {
            (table, Part::ForeignKey, Some(name))
        }
        Change::Constraint(ConstraintChange::AddCheck { table, name, .. }) => {
            (table, Part::Check, Some(name))
        }
        Change::Constraint(ConstraintChange::SetExclusion {
            table,
            name,
            to: Some(_),
            ..
        }) => (table, Part::Exclusion, Some(name)),
        _ => return None,
    })
}

/// The domain checks a step creates, under the domain's name as the step has it.
// The complement creates no domain check.
#[allow(clippy::wildcard_enum_match_arm)]
pub fn added_checks(change: &Change) -> Vec<(&Uid, &ObjectLocalName)> {
    match change {
        Change::Type(TypeChange::CreateType {
            uid, definition, ..
        }) => match definition.as_ref() {
            ManagedType::Domain { checks, .. } => checks.keys().map(|c| (uid, c)).collect(),
            ManagedType::Enum { .. } => Vec::new(),
        },
        Change::TypeValue(TypeValueChange::AlterDomain {
            uid,
            from,
            to,
            half: DomainHalf::Tighten,
            ..
        }) => DomainDelta::of(from, to).map_or_else(Vec::new, |delta| {
            delta
                .add_checks
                .into_iter()
                .map(|(c, _)| (uid, c))
                .collect()
        }),
        _ => Vec::new(),
    }
}

/// What the plan makes anew under a standing identity: a rebuilt type (a new object
/// renamed over the old, whose domain checks start with no comment) and the checks a
/// step adds. A created type is not here: its identity has nothing in the base.
#[derive(Default)]
struct RemadeTypes<'a> {
    rebuilt: BTreeSet<&'a Uid>,
    checks: BTreeSet<(&'a Uid, &'a ObjectLocalName)>,
}

// The complement makes no type anew.
#[allow(clippy::wildcard_enum_match_arm)]
fn remade_types(planned: &[Change]) -> RemadeTypes<'_> {
    let mut out = RemadeTypes::default();
    for change in planned {
        out.checks.extend(added_checks(change));
        if let Change::TypeValue(TypeValueChange::EnumRebuild {
            uid,
            step: EnumRebuildStep::Create { .. },
            ..
        }) = change
        {
            out.rebuilt.insert(uid);
        }
    }
    out
}

/// The `SetComment` changes the declared types and domain checks need.
fn type_changes(
    base: Side<'_>,
    (declared, declared_ids): (Side<'_>, &IdsIndex<'_>),
    planned: &[Change],
    out: &mut Vec<Change>,
) {
    if declared.schema.type_descriptions.is_empty() {
        return;
    }
    let remade = remade_types(planned);
    for (name, wanted) in &declared.schema.type_descriptions {
        let (Some(uid), Some(definition)) =
            (declared_ids.type_uid(name), declared.schema.types.get(name))
        else {
            continue;
        };
        // A rebuild's swap carries the comment the old type had, which a script
        // planned without a database has not read: the declared one, `""` too, is
        // written over it (DEC-2729.4).
        let rebuilt = remade.rebuilt.contains(uid);
        let was = comments_of(base, uid).filter(|_| !rebuilt);
        let mut push = |target, text: Option<&Text>| {
            out.push(Change::TableProperty(TablePropertyChange::SetComment {
                target,
                text: text.cloned(),
            }));
        };
        if let Some(want) = &wanted.description {
            let want = comment(Some(want));
            if rebuilt || want != was.and_then(|t| comment(t.description.as_ref())) {
                let target = CommentTarget::Type {
                    uid: uid.clone(),
                    name: name.clone(),
                };
                push(target, want);
            }
        }
        let ManagedType::Domain { checks, .. } = definition else {
            continue;
        };
        for (check, want) in &wanted.checks {
            if !checks.contains_key(check) {
                continue;
            }
            let want = comment(Some(want));
            let have = was
                .filter(|_| !remade.checks.contains(&(uid, check)))
                .and_then(|t| comment(t.checks.get(check)));
            if want != have {
                let target = CommentTarget::DomainConstraint {
                    uid: uid.clone(),
                    domain: name.clone(),
                    name: check.clone(),
                };
                push(target, want);
            }
        }
    }
}

/// The comments `side` holds on the type with identity `uid`, under the name it has
/// there: its old one where the plan renames it.
fn comments_of<'a>(side: Side<'a>, uid: &Uid) -> Option<&'a TypeDescriptions> {
    side.schema.type_descriptions.get(side.ids.types.get(uid)?)
}

/// The target of the part of `spec`, the table as declared, that is keyed by `part`
/// and `name`, on the table the statement finds at `on`. A primary key is keyed with
/// no name: the statement takes the one it is declared with, or none.
pub(crate) fn part_target(
    uid: Uid,
    on: TableName,
    spec: &Table,
    part: Part,
    name: Option<&ObjectLocalName>,
) -> Option<CommentTarget> {
    let name = if part == Part::PrimaryKey {
        spec.primary_key.as_ref()?.name.as_ref()
    } else {
        name
    };
    CommentTarget::part(uid, on, part, name)
}

/// Whether `table` has the part itself, commented or not: one lookup, since a caller asks
/// it of every part of a table.
fn has_part(table: &Table, part: Part, name: Option<&ObjectLocalName>) -> bool {
    let named = |held: &dyn Fn(&ObjectLocalName) -> bool| name.is_some_and(held);
    match part {
        Part::PrimaryKey => table.primary_key.is_some(),
        Part::Unique => named(&|n| table.unique.contains_key(n)),
        Part::ForeignKey => named(&|n| table.foreign_keys.contains_key(n)),
        Part::Check => named(&|n| table.checks.contains_key(n)),
        Part::Exclusion => named(&|n| table.exclude.contains_key(n)),
        Part::Index => named(&|n| table.indexes.contains_key(n)),
        // Neither holds a comment.
        Part::Computed | Part::Policy => false,
    }
}

/// The `SetComment` changes the declared descriptions need, given the changes already
/// planned. Empty for a dialect that does not hold descriptions: the caller asks first.
pub(crate) fn changes(base: Side<'_>, declared: Side<'_>, planned: &[Change]) -> Vec<Change> {
    let created: BTreeSet<_> = planned
        .iter()
        .filter_map(|c| {
            if let Change::Table(TableChange::CreateTable { name, .. }) = c {
                Some(name)
            } else {
                None
            }
        })
        .collect();
    let added: BTreeSet<_> = planned
        .iter()
        .filter_map(|c| {
            if let Change::Column(ColumnChange::AddColumn { table, name, .. }) = c {
                Some((table, name))
            } else {
                None
            }
        })
        .collect();
    let remade: BTreeSet<_> = planned.iter().filter_map(added_part).collect();
    // The tables this plan detaches, under their declared names. A partition's read holds
    // neither its columns' comments nor those of what it takes from its parent, and a
    // detach keeps both. Those texts are unread, not absent (#3284): whatever the table
    // declares on them is written, an empty text too.
    let detached: BTreeSet<&TableName> = planned
        .iter()
        .filter_map(|c| {
            if let Change::Partition(PartitionChange::DetachPartition { table, .. }) = c {
                Some(table)
            } else {
                None
            }
        })
        .collect();
    let declared_ids = declared.ids.index();
    let mut out = Vec::new();
    for (name, table) in &declared.schema.tables {
        let Some(uid) = declared_ids.table_uid(name) else {
            continue;
        };
        let was = base
            .ids
            .tables
            .get(uid)
            .and_then(|old| base.schema.tables.get(old))
            .filter(|_| !created.contains(name));
        if let Some(want) = &table.description {
            let want = comment(Some(want));
            if want != was.and_then(|t| comment(t.description.as_ref())) {
                out.push(Change::TableProperty(TablePropertyChange::SetComment {
                    target: CommentTarget::Table {
                        uid: uid.clone(),
                        table: name.clone(),
                    },
                    text: want.cloned(),
                }));
            }
        }
        for (part, part_name) in table.commented_parts() {
            let Some(want) = table.part_descriptions.get(part, part_name) else {
                continue;
            };
            let have = was
                .filter(|_| !remade.contains(&(name, part, part_name)))
                .and_then(|t| comment(t.part_descriptions.get(part, part_name)));
            let want = comment(Some(want));
            // What the partition holds of its own, its read held with its comment.
            let unread =
                detached.contains(name) && !was.is_some_and(|t| has_part(t, part, part_name));
            if (unread || want != have)
                && let Some(target) = part_target(uid.clone(), name.clone(), table, part, part_name)
            {
                out.push(Change::TableProperty(TablePropertyChange::SetComment {
                    target,
                    text: want.cloned(),
                }));
            }
        }
        for (column, spec) in &table.columns {
            let Some(want) = &spec.description else {
                continue;
            };
            let Some(column_uid) = declared_ids.column_uid(&name.column(column)) else {
                continue;
            };
            let have = (!added.contains(&(name, column)))
                .then(|| {
                    let old = base.ids.columns.get(column_uid)?;
                    was?.columns.get(&old.name)
                })
                .flatten()
                .and_then(|c| comment(c.description.as_ref()));
            let want = comment(Some(want));
            if detached.contains(name) || want != have {
                out.push(Change::TableProperty(TablePropertyChange::SetComment {
                    target: CommentTarget::Column {
                        uid: column_uid.clone(),
                        column: name.column(column),
                    },
                    text: want.cloned(),
                }));
            }
        }
    }
    type_changes(base, (declared, &declared_ids), planned, &mut out);
    out
}

/// How many comments the database holds on declared objects whose declaration
/// has no `description` key. Not drift and not a change: the plan counts them in one
/// informational line so an unmanaged comment is not invisible (DEC-2729.1).
/// `live` is under the recorded identities and `declared` under the resolved ones.
pub fn undeclared(live: Side<'_>, declared: Side<'_>) -> usize {
    let mut count = undeclared_on_types(live, declared);
    for (name, table) in &declared.schema.tables {
        let Some(held) = live.schema.tables.get(name) else {
            continue;
        };
        if table.description.is_none() && comment(held.description.as_ref()).is_some() {
            count += 1;
        }
        count += table
            .commented_parts()
            .filter(|(part, name)| {
                table.part_descriptions.get(*part, *name).is_none()
                    && comment(held.part_descriptions.get(*part, *name)).is_some()
            })
            .count();
        count += table
            .columns
            .iter()
            .filter(|(column, spec)| {
                spec.description.is_none()
                    && held
                        .columns
                        .get(*column)
                        .is_some_and(|c| comment(c.description.as_ref()).is_some())
            })
            .count();
    }
    count
}

fn undeclared_on_types(live: Side<'_>, declared: Side<'_>) -> usize {
    if live.schema.type_descriptions.is_empty() {
        return 0;
    }
    let declared_ids = declared.ids.type_index();
    declared
        .schema
        .types
        .iter()
        .filter_map(|(name, definition)| {
            let held = comments_of(live, declared_ids.get(name)?)?;
            Some((name, definition, held))
        })
        .map(|(name, definition, held)| {
            let wanted = declared.schema.type_descriptions.get(name);
            let own = wanted.is_none_or(|t| t.description.is_none())
                && comment(held.description.as_ref()).is_some();
            let checks = match definition {
                ManagedType::Domain { checks, .. } => checks
                    .keys()
                    .filter(|check| {
                        wanted.is_none_or(|t| !t.checks.contains_key(*check))
                            && comment(held.checks.get(*check)).is_some()
                    })
                    .count(),
                ManagedType::Enum { .. } => 0,
            };
            usize::from(own) + checks
        })
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::identity::Context;
    use crate::schema_diff::diff;
    use indexmap::IndexMap;
    use pbps_dialect::{DescribingDialect, MinimalDialect};
    use pbps_model::ColumnChange;
    use pbps_model::TableChange;
    use pbps_model::TablePropertyChange;
    use pbps_model::{Column, Hints, IdsFile, Intent, Schema, TypeRef};

    fn ctx() -> Context {
        Context {
            operator: "leon".into(),
            today: "2026-08-30".into(),
        }
    }

    /// [`undeclared`] as the plan asks it: `live` under its own identities, `declared`
    /// under those resolved from them with `intents`.
    fn counted_after(live: &Schema, declared: &Schema, intents: &[Intent]) -> usize {
        let live_ids = crate::resolve(live, &IdsFile::default(), &[], &ctx())
            .unwrap()
            .ids;
        let declared_ids = crate::resolve(declared, &live_ids, intents, &ctx())
            .unwrap()
            .ids;
        undeclared(
            Side {
                schema: live,
                ids: &live_ids,
            },
            Side {
                schema: declared,
                ids: &declared_ids,
            },
        )
    }

    fn counted(live: &Schema, declared: &Schema) -> usize {
        counted_after(live, declared, &[])
    }

    /// [`undeclared`] over two schemas with no object, and so no identity, in common.
    fn counted_apart(live: &Schema, declared: &Schema) -> usize {
        let ids = |schema| {
            crate::resolve(schema, &IdsFile::default(), &[], &ctx())
                .unwrap()
                .ids
        };
        let (live_ids, declared_ids) = (ids(live), ids(declared));
        undeclared(
            Side {
                schema: live,
                ids: &live_ids,
            },
            Side {
                schema: declared,
                ids: &declared_ids,
            },
        )
    }

    fn column(description: Option<&str>) -> Column {
        let mut c = Column::new("int".parse().unwrap());
        c.description = description.map(Into::into);
        c
    }

    fn schema(name: &str, table: Option<&str>, column_text: Option<&str>) -> Schema {
        let mut columns = IndexMap::new();
        columns.insert("a".into(), column(column_text));
        let table = Table {
            description: table.map(Into::into),
            columns,
            ..Default::default()
        };
        let mut s = Schema::default();
        s.tables.insert(name.parse().unwrap(), table);
        s
    }

    /// The comment changes of `base` -> `declared`, in plan order, under `dialect`; the
    /// plan's other changes are returned beside them.
    fn plan(
        dialect: &(impl pbps_dialect::Dialect + ?Sized),
        base: &Schema,
        declared: &Schema,
        intents: &[Intent],
    ) -> Vec<Change> {
        let base_ids = crate::resolve(base, &IdsFile::default(), &[], &ctx())
            .unwrap()
            .ids;
        let declared_ids = crate::resolve(declared, &base_ids, intents, &ctx())
            .unwrap()
            .ids;
        diff(
            Side {
                schema: base,
                ids: &base_ids,
            },
            Side {
                schema: declared,
                ids: &declared_ids,
            },
            dialect,
            &Hints::default(),
        )
        .unwrap()
        .changes()
        .changes
        .iter()
        .map(|p| p.change.clone())
        .collect()
    }

    /// The object a comment is on: `table`, `table.column`, `table#Kind name`, `type`
    /// or `domain#check`.
    fn spelled(target: &CommentTarget) -> String {
        if let Some(column) = target.column() {
            return column.raw().to_string();
        }
        if let CommentTarget::DomainConstraint { domain, name, .. } = target {
            return [&domain.raw().to_string(), "#", name.raw()].concat();
        }
        if let Some(name) = target.type_name() {
            return name.raw().to_string();
        }
        let table = target.table().expect("a table's object").raw().to_string();
        match target.table_part() {
            None => table,
            Some((part, name)) => {
                let name = name.map_or(String::new(), |n| [" ", n.raw()].concat());
                format!("{table}#{part:?}{name}")
            }
        }
    }

    /// Sorted: the order among comments is the plan's sort, not a property under test.
    fn comments(changes: &[Change]) -> Vec<(String, Option<String>)> {
        let mut found: Vec<_> = changes
            .iter()
            .filter_map(|c| {
                let Change::TableProperty(TablePropertyChange::SetComment { target, text }) = c
                else {
                    return None;
                };
                Some((spelled(target), text.as_ref().map(|t| t.raw().to_owned())))
            })
            .collect();
        found.sort();
        found
    }

    /// No `description` key is a comment nobody manages: nothing is planned, whatever the
    /// database holds. Negative: the same comment, once declared with another text, is.
    #[test]
    fn an_undeclared_comment_is_left_alone_and_a_declared_change_is_planned() {
        let base = schema("app.t", Some("held"), Some("held column"));
        let undeclared = schema("app.t", None, None);
        assert!(comments(&plan(&DescribingDialect, &base, &undeclared, &[])).is_empty());
        let edited = schema("app.t", Some("new"), Some("held column"));
        assert_eq!(
            comments(&plan(&DescribingDialect, &base, &edited, &[])),
            [("app.t".to_owned(), Some("new".to_owned()))]
        );
        let edited = schema("app.t", Some("held"), Some("new"));
        assert_eq!(
            comments(&plan(&DescribingDialect, &base, &edited, &[])),
            [("app.t.a".to_owned(), Some("new".to_owned()))]
        );
        // Negative: the declaration equal to the database plans nothing.
        let same = schema("app.t", Some("held"), Some("held column"));
        assert!(comments(&plan(&DescribingDialect, &base, &same, &[])).is_empty());
    }

    /// `""` is managed as no comment: it removes one, and plans nothing where there is none
    /// (the engine stores an empty comment as none).
    #[test]
    fn an_empty_description_removes_a_comment_and_plans_nothing_where_there_is_none() {
        let base = schema("app.t", Some("held"), Some("held column"));
        let empty = schema("app.t", Some(""), Some(""));
        assert_eq!(
            comments(&plan(&DescribingDialect, &base, &empty, &[])),
            [("app.t".to_owned(), None), ("app.t.a".to_owned(), None)]
        );
        let bare = schema("app.t", None, None);
        assert!(comments(&plan(&DescribingDialect, &bare, &empty, &[])).is_empty());
    }

    /// A created table and an added column have no comment to compare with: the declared
    /// text is written after the create. Negative: a table that stands and a column that
    /// stands are not written again.
    #[test]
    fn a_created_table_and_an_added_column_get_their_declared_comment() {
        let empty = Schema::default();
        let created = schema("app.t", Some("a table"), Some("a column"));
        let changes = plan(&DescribingDialect, &empty, &created, &[]);
        assert_eq!(
            comments(&changes),
            [
                ("app.t".to_owned(), Some("a table".to_owned())),
                ("app.t.a".to_owned(), Some("a column".to_owned()))
            ]
        );
        let create = changes
            .iter()
            .position(|c| matches!(c, Change::Table(TableChange::CreateTable { .. })))
            .unwrap();
        assert!(changes.iter().enumerate().all(|(at, c)| !matches!(
            c,
            Change::TableProperty(TablePropertyChange::SetComment { .. })
        ) || at > create));
        let mut grown = schema("app.t", Some("a table"), Some("a column"));
        grown
            .tables
            .get_mut(&"app.t".parse::<pbps_model::TableName>().unwrap())
            .unwrap()
            .columns
            .insert("b".into(), column(Some("added")));
        let base = schema("app.t", Some("a table"), Some("a column"));
        assert_eq!(
            comments(&plan(&DescribingDialect, &base, &grown, &[])),
            [("app.t.b".to_owned(), Some("added".to_owned()))]
        );
    }

    /// An object the plan replaces, or a column it drops and adds again, loses its comment with
    /// the drop (measured on 16 and 18): the declared text is written again after the create,
    /// though the database held the same text a moment before.
    #[test]
    fn a_replaced_table_and_a_readded_column_get_their_declared_comment_again() {
        let base = schema("app.t", Some("same"), Some("same column"));
        let declared = base.clone();
        let base_ids = crate::resolve(&base, &IdsFile::default(), &[], &ctx())
            .unwrap()
            .ids;
        let run = |declared_ids: &IdsFile| {
            diff(
                Side {
                    schema: &base,
                    ids: &base_ids,
                },
                Side {
                    schema: &declared,
                    ids: declared_ids,
                },
                &DescribingDialect,
                &Hints::default(),
            )
            .unwrap()
            .changes()
            .changes
            .iter()
            .map(|p| p.change.clone())
            .collect::<Vec<_>>()
        };
        // Same identities: nothing to write.
        assert!(comments(&run(&base_ids)).is_empty());
        // A new identity for the table: dropped and created, both comments written again.
        let fresh = crate::resolve(&declared, &IdsFile::default(), &[], &ctx())
            .unwrap()
            .ids;
        let changes = run(&fresh);
        assert!(
            changes
                .iter()
                .any(|c| matches!(c, Change::Table(TableChange::DropTable { .. })))
        );
        assert_eq!(
            comments(&changes),
            [
                ("app.t".to_owned(), Some("same".to_owned())),
                ("app.t.a".to_owned(), Some("same column".to_owned()))
            ]
        );
        // The same table with a new identity for its column: dropped and added, one comment.
        let mut readded = base_ids.clone();
        let old = readded.columns.keys().next().unwrap().clone();
        let name = readded.columns.remove(&old).unwrap();
        readded.columns.insert("c_zzzzzz".parse().unwrap(), name);
        let changes = run(&readded);
        assert!(
            changes
                .iter()
                .any(|c| matches!(c, Change::Column(ColumnChange::AddColumn { .. })))
        );
        assert_eq!(
            comments(&changes),
            [("app.t.a".to_owned(), Some("same column".to_owned()))]
        );
    }

    /// A comment follows its object's identity: a rename keeps it, so a pure rename plans no
    /// comment; a rename beside an edit plans one, under the final name. A comment is not
    /// rename intent either way.
    #[test]
    fn a_rename_keeps_the_comment_and_a_rename_with_an_edit_plans_one_under_the_final_name() {
        let base = schema("app.old", Some("held"), Some("held column"));
        let renamed = schema("app.new", Some("held"), Some("held column"));
        let intent = [Intent::RenameTable {
            from: "app.old".parse().unwrap(),
            to: "app.new".parse().unwrap(),
        }];
        let changes = plan(&DescribingDialect, &base, &renamed, &intent);
        assert!(
            changes
                .iter()
                .any(|c| matches!(c, Change::Table(TableChange::RenameTable { .. })))
        );
        assert!(comments(&changes).is_empty(), "{changes:?}");
        let edited = schema("app.new", Some("edited"), Some("held column"));
        let changes = plan(&DescribingDialect, &base, &edited, &intent);
        assert_eq!(
            comments(&changes),
            [("app.new".to_owned(), Some("edited".to_owned()))]
        );
        let rename = changes
            .iter()
            .position(|c| matches!(c, Change::Table(TableChange::RenameTable { .. })))
            .unwrap();
        let comment = changes
            .iter()
            .position(|c| {
                matches!(
                    c,
                    Change::TableProperty(TablePropertyChange::SetComment { .. })
                )
            })
            .unwrap();
        assert!(rename < comment, "{changes:?}");
    }

    /// An engine that does not hold descriptions plans none, whatever the declarations say
    /// (SQL Server stays as it was).
    #[test]
    fn an_engine_that_does_not_hold_descriptions_plans_no_comment() {
        let base = schema("app.t", Some("held"), Some("held column"));
        let edited = schema("app.t", Some("new"), Some("new"));
        assert!(comments(&plan(&MinimalDialect, &base, &edited, &[])).is_empty());
        assert!(!comments(&plan(&DescribingDialect, &base, &edited, &[])).is_empty());
    }

    /// `schema` with an index `ix` over `column`, with `description`.
    fn indexed(column_name: &str, description: Option<&str>) -> Schema {
        let mut s = schema("app.t", None, None);
        let t = s.tables.values_mut().next().unwrap();
        t.columns.insert("b".into(), column(None));
        t.indexes.insert(
            "ix".into(),
            pbps_model::Index {
                columns: vec![pbps_model::IndexColumn::column(column_name)],
                include: Vec::new(),
                unique: false,
                filter: None,
                method: Default::default(),
                storage_parameters: Default::default(),
                filegroup: None,
            },
        );
        if let Some(text) = description {
            t.part_descriptions.indexes.insert("ix".into(), text.into());
        }
        s
    }

    /// `indexed` without its index.
    fn unindexed() -> Schema {
        let mut s = indexed("a", None);
        s.tables.values_mut().next().unwrap().indexes.clear();
        s
    }

    fn on_ix(text: Option<&str>) -> Vec<(String, Option<String>)> {
        vec![("app.t#Index ix".to_owned(), text.map(str::to_owned))]
    }

    fn position(changes: &[Change], wanted: impl Fn(&Change) -> bool) -> usize {
        changes.iter().position(wanted).unwrap()
    }

    /// An index's comment follows the same rule as a table's: managed only where declared,
    /// `""` removes one, and an equal text plans nothing. A comment alone is no change of the
    /// index.
    #[test]
    fn an_index_comment_is_managed_only_where_declared() {
        let held = indexed("a", Some("held"));
        let run = |base: &Schema, declared: &Schema| plan(&DescribingDialect, base, declared, &[]);
        assert!(run(&held, &indexed("a", None)).is_empty());
        assert!(run(&held, &held).is_empty());
        for (declared, text) in [("new", Some("new")), ("", None)] {
            let changes = run(&held, &indexed("a", Some(declared)));
            assert_eq!(comments(&changes), on_ix(text));
            assert_eq!(changes.len(), 1, "the index stands: {changes:?}");
        }
        assert!(run(&indexed("a", None), &indexed("a", Some(""))).is_empty());
        assert!(
            comments(&plan(
                &MinimalDialect,
                &held,
                &indexed("a", Some("new")),
                &[]
            ))
            .is_empty(),
            "an engine that holds no description plans none"
        );
    }

    /// A created index and a rebuilt one have no comment: the declared text is written after
    /// the add, though the database held the same text. Negatives: none is written for a
    /// rebuilt index with no declared text or `""`, and a drop plans none.
    #[test]
    fn a_created_and_a_rebuilt_index_get_their_comment_after_the_add() {
        let add = |c: &Change| matches!(c, Change::Index(IndexChange::AddIndex { .. }));
        let set = |c: &Change| {
            matches!(
                c,
                Change::TableProperty(TablePropertyChange::SetComment { .. })
            )
        };
        let run = |base: &Schema, declared: &Schema| plan(&DescribingDialect, base, declared, &[]);
        for base in [unindexed(), indexed("a", Some("same"))] {
            let changes = run(&base, &indexed("b", Some("same")));
            assert_eq!(comments(&changes), on_ix(Some("same")), "{changes:?}");
            assert!(
                position(&changes, add) < position(&changes, set),
                "{changes:?}"
            );
        }
        for silent in [None, Some("")] {
            let changes = run(&indexed("a", Some("same")), &indexed("b", silent));
            assert!(changes.iter().any(add), "{changes:?}");
            assert!(comments(&changes).is_empty(), "{silent:?}: {changes:?}");
        }
        let dropped = run(&indexed("a", Some("same")), &unindexed());
        assert!(
            dropped
                .iter()
                .any(|c| matches!(c, Change::Index(IndexChange::DropIndex { .. })))
        );
        assert!(comments(&dropped).is_empty(), "{dropped:?}");
    }

    /// A partition's own index is the partition's: its comment is written on it, under the
    /// partition's name. Negative: the parent's index of another name, with no
    /// `description`, gets none.
    #[test]
    fn a_partitions_own_index_gets_its_own_comment() {
        let parent = |own: bool| {
            let mut s = indexed("a", None);
            let name: pbps_model::TableName = "app.t".parse().unwrap();
            s.tables.get_mut(&name).unwrap().partition_by = Some(pbps_model::PartitionBy {
                strategy: Default::default(),
                columns: vec!["a".into()],
                external: false,
            });
            let mut part = Table {
                partition_of: Some(pbps_model::PartitionOf {
                    parent: name,
                    bound: pbps_model::PartitionBound::Default,
                    columns: Default::default(),
                }),
                ..Default::default()
            };
            if own {
                let index = s.tables.values().next().unwrap().indexes["ix"].clone();
                part.indexes.insert("own".into(), index);
                part.part_descriptions
                    .indexes
                    .insert("own".into(), "its own".into());
            }
            s.tables.insert("app.t_1".parse().unwrap(), part);
            s
        };
        let changes = plan(&DescribingDialect, &parent(false), &parent(true), &[]);
        assert_eq!(
            comments(&changes),
            [("app.t_1#Index own".to_owned(), Some("its own".to_owned()))],
            "{changes:?}"
        );
    }

    /// A table rename keeps its indexes' comments: nothing is written for the new name.
    #[test]
    fn a_renamed_table_keeps_its_index_comment() {
        let base = indexed("a", Some("held"));
        let mut renamed = base.clone();
        let (_, t) = renamed.tables.pop_first().unwrap();
        renamed.tables.insert("app.new".parse().unwrap(), t);
        let changes = plan(
            &DescribingDialect,
            &base,
            &renamed,
            &[Intent::RenameTable {
                from: "app.t".parse().unwrap(),
                to: "app.new".parse().unwrap(),
            }],
        );
        assert!(!changes.is_empty());
        assert!(comments(&changes).is_empty(), "{changes:?}");
    }

    /// The plan's count takes an index's undeclared comment. Negatives: a declared one, an
    /// empty one, and one on an index nothing declares are not counted.
    #[test]
    fn an_undeclared_index_comment_is_counted() {
        let live = indexed("a", Some("held"));
        assert_eq!(counted(&live, &indexed("a", None)), 1);
        assert_eq!(counted(&live, &indexed("a", Some(""))), 0);
        assert_eq!(counted(&live, &unindexed()), 0);
        assert_eq!(counted(&indexed("a", Some("")), &indexed("a", None)), 0);
    }

    /// The count the plan reports: a comment the database holds on a declared object whose
    /// declaration has no `description`. Negative: a declared one, an empty one, and one on an
    /// object nothing declares are not counted.
    #[test]
    fn undeclared_comments_are_counted_only_on_declared_objects() {
        let live = schema("app.t", Some("held"), Some("held column"));
        assert_eq!(counted(&live, &schema("app.t", None, None)), 2);
        assert_eq!(counted(&live, &schema("app.t", Some(""), None)), 1);
        assert_eq!(counted(&live, &schema("app.t", Some("x"), Some("y"))), 0);
        assert_eq!(counted_apart(&live, &schema("app.other", None, None)), 0);
        let quiet = schema("app.t", Some(""), Some(""));
        assert_eq!(counted(&quiet, &schema("app.t", None, None)), 0);
    }

    /// One constraint of each kind, by the name it is keyed by.
    const CONSTRAINTS: [(Part, Option<&str>); 5] = [
        (Part::PrimaryKey, None),
        (Part::Unique, Some("uq")),
        (Part::ForeignKey, Some("fk")),
        (Part::Check, Some("ck")),
        (Part::Exclusion, Some("ex")),
    ];

    /// `app.t` with a constraint of each kind over `over`, so that naming another column
    /// replaces each of them, and `app.r` its foreign key refers to. `key` names the primary
    /// key, and `text` is the comment declared on every constraint.
    fn constrained(over: &str, key: Option<&str>, text: Option<&str>) -> Schema {
        let mut s = schema("app.t", None, None);
        let t = s.tables.values_mut().next().unwrap();
        t.columns.insert("b".into(), column(None));
        t.columns.values_mut().for_each(|c| c.nullable = false);
        let over_columns = vec![pbps_model::ColumnName::from(over)];
        t.primary_key = Some(pbps_model::PrimaryKey {
            name: key.map(Into::into),
            columns: over_columns.clone(),
            storage_parameters: Default::default(),
            filegroup: None,
        });
        t.unique.insert(
            "uq".into(),
            pbps_model::UniqueConstraint {
                columns: over_columns.clone(),
                storage_parameters: Default::default(),
                filegroup: None,
            },
        );
        t.foreign_keys.insert(
            "fk".into(),
            pbps_model::ForeignKey {
                columns: over_columns.clone(),
                references_table: "app.r".parse().unwrap(),
                references_columns: vec!["a".into()],
                on_delete: Default::default(),
                on_update: Default::default(),
            },
        );
        t.checks.insert(
            "ck".into(),
            pbps_model::CheckConstraint {
                expression: format!("{over} > 0"),
            },
        );
        t.exclude.insert(
            "ex".into(),
            pbps_model::ExclusionConstraint {
                method: pbps_model::IndexMethod::Gist,
                keys: vec![pbps_model::ExclusionKey {
                    key: pbps_model::IndexColumn::column(over),
                    operator: pbps_model::OperatorRef::symbol("=").unwrap(),
                }],
                include: Vec::new(),
                filter: None,
                storage_parameters: Default::default(),
                timing: Default::default(),
            },
        );
        if let Some(text) = text {
            for (part, name) in CONSTRAINTS {
                describe(&mut s, part, name, text);
            }
        }
        let mut referred = schema("app.r", None, None);
        let r = referred.tables.values_mut().next().unwrap();
        r.columns.values_mut().for_each(|c| c.nullable = false);
        r.primary_key = Some(pbps_model::PrimaryKey {
            name: None,
            columns: vec!["a".into()],
            storage_parameters: Default::default(),
            filegroup: None,
        });
        s.tables.append(&mut referred.tables);
        s
    }

    fn describe(s: &mut Schema, part: Part, name: Option<&str>, text: &str) {
        let t: TableName = "app.t".parse().unwrap();
        s.tables.get_mut(&t).unwrap().part_descriptions.set(
            part,
            name.map(ObjectLocalName::from).as_ref(),
            text.into(),
        );
    }

    fn on_part(part: Part, name: Option<&str>) -> String {
        let name = name.map_or(String::new(), |n| [" ", n].concat());
        format!("app.t#{part:?}{name}")
    }

    /// A part is looked up by its kind and name, commented or not. Negatives: another name,
    /// another kind's name, and a table without the part.
    #[test]
    fn a_part_is_found_by_its_own_kind_and_name_whether_or_not_it_is_commented() {
        let mut whole = constrained("a", None, None);
        let table = whole.tables.get_mut(&"app.t".parse().unwrap()).unwrap();
        table.indexes.insert(
            "ix".into(),
            pbps_model::Index {
                columns: vec![pbps_model::IndexColumn::column("b")],
                include: Vec::new(),
                unique: false,
                filter: None,
                method: Default::default(),
                storage_parameters: Default::default(),
                filegroup: None,
            },
        );
        assert!(table.part_descriptions.is_empty());
        let empty = Table::default();
        let other = ObjectLocalName::from("other");
        for (part, name) in CONSTRAINTS.into_iter().chain([(Part::Index, Some("ix"))]) {
            let name = name.map(ObjectLocalName::from);
            assert!(has_part(table, part, name.as_ref()), "{part:?}");
            assert!(!has_part(&empty, part, name.as_ref()), "{part:?}");
            if name.is_some() {
                assert!(!has_part(table, part, Some(&other)), "{part:?}");
                assert!(!has_part(table, part, None), "{part:?}");
            }
        }
        assert!(!has_part(table, Part::Check, Some(&"uq".into())));
    }

    /// Whether the step adds the constraint of kind `part`.
    fn adds(change: &Change, part: Part) -> bool {
        added_part(change).is_some_and(|(_, added, _)| added == part)
    }

    /// A constraint's comment follows the same rule as a table's, for each kind: managed only
    /// where declared, `""` removes one, an equal text plans nothing, and a comment alone is no
    /// change of the constraint. The count takes the undeclared one.
    #[test]
    fn a_constraint_comment_is_managed_only_where_declared() {
        let bare = constrained("a", None, None);
        let run = |base: &Schema, declared: &Schema| plan(&DescribingDialect, base, declared, &[]);
        for (part, name) in CONSTRAINTS {
            let with = |text: &str| {
                let mut s = bare.clone();
                describe(&mut s, part, name, text);
                s
            };
            let held = with("held");
            assert!(run(&held, &bare).is_empty(), "{part:?}");
            assert!(run(&held, &held).is_empty(), "{part:?}");
            assert!(run(&bare, &with("")).is_empty(), "{part:?}");
            for (declared, text) in [("new", Some("new")), ("", None)] {
                let changes = run(&held, &with(declared));
                assert_eq!(
                    comments(&changes),
                    [(on_part(part, name), text.map(str::to_owned))]
                );
                assert_eq!(changes.len(), 1, "the constraint stands: {changes:?}");
            }
            assert_eq!(counted(&held, &bare), 1, "{part:?}");
            assert_eq!(counted(&held, &with("")), 0, "{part:?}");
        }
    }

    /// A constraint the plan creates or replaces has no comment: the declared text is written
    /// after the add, though the database held the same text. A constraint under a new name is
    /// one of these, so its comment goes with it. Negatives: a replacement with no declared
    /// text or `""` writes none, and a drop writes none.
    #[test]
    fn a_created_and_a_replaced_constraint_get_their_comment_after_the_add() {
        let run = |base: &Schema, declared: &Schema| plan(&DescribingDialect, base, declared, &[]);
        let mut every: Vec<_> = CONSTRAINTS
            .iter()
            .map(|(part, name)| (on_part(*part, *name), Some("same".to_owned())))
            .collect();
        every.sort();
        let changes = run(
            &constrained("a", None, Some("same")),
            &constrained("b", None, Some("same")),
        );
        assert_eq!(comments(&changes), every, "{changes:?}");
        for (part, _) in CONSTRAINTS {
            let added = position(&changes, |c| adds(c, part));
            let set = position(&changes, |c| {
                matches!(c, Change::TableProperty(TablePropertyChange::SetComment { target, .. })
                    if target.table_part().is_some_and(|(p, _)| p == part))
            });
            assert!(added < set, "{part:?}: {changes:?}");
        }
        for silent in [None, Some("")] {
            let changes = run(
                &constrained("a", None, Some("same")),
                &constrained("b", None, silent),
            );
            assert!(changes.iter().any(|c| adds(c, Part::Check)), "{changes:?}");
            assert!(comments(&changes).is_empty(), "{silent:?}: {changes:?}");
        }
        // A created table: the same comments, whether the create carries the part or a later
        // step adds it.
        let mut without = constrained("a", None, None);
        without
            .tables
            .remove(&"app.t".parse::<TableName>().unwrap());
        assert_eq!(
            comments(&run(&without, &constrained("a", None, Some("same")))),
            every
        );
        // Renamed, which is a drop and an add.
        let mut base = constrained("a", None, None);
        describe(&mut base, Part::Check, Some("ck"), "same");
        let mut renamed = constrained("a", None, None);
        let t: TableName = "app.t".parse().unwrap();
        let checks = &mut renamed.tables.get_mut(&t).unwrap().checks;
        let check = checks.remove("ck").unwrap();
        checks.insert("ck2".into(), check);
        describe(&mut renamed, Part::Check, Some("ck2"), "same");
        assert_eq!(
            comments(&run(&base, &renamed)),
            [(on_part(Part::Check, Some("ck2")), Some("same".to_owned()))]
        );
        let mut dropped = base.clone();
        dropped.tables.get_mut(&t).unwrap().checks.clear();
        dropped.tables.get_mut(&t).unwrap().part_descriptions = Default::default();
        let changes = run(&base, &dropped);
        assert!(!changes.is_empty());
        assert!(comments(&changes).is_empty(), "{changes:?}");
    }

    /// A primary key's comment is written under the name it is declared with, and with none
    /// where the database names it. A partition's own constraint is the partition's.
    #[test]
    fn a_primary_keys_target_takes_its_declared_name_and_a_partitions_own_is_its_own() {
        use pbps_model::CommentedConstraint;
        for key in [None, Some("t_key")] {
            let held = constrained("a", key, Some("held"));
            let changes = plan(
                &DescribingDialect,
                &held,
                &constrained("a", key, Some("new")),
                &[],
            );
            let named: Vec<_> = changes
                .iter()
                .filter_map(|c| {
                    let Change::TableProperty(TablePropertyChange::SetComment {
                        target:
                            CommentTarget::Constraint {
                                constraint: CommentedConstraint::PrimaryKey { name },
                                ..
                            },
                        ..
                    }) = c
                    else {
                        return None;
                    };
                    Some(name.as_ref().map(|n| n.raw()))
                })
                .collect();
            assert_eq!(named, [key], "{changes:?}");
        }
        let parent = |own: bool| {
            let mut s = schema("app.t", None, None);
            let name: TableName = "app.t".parse().unwrap();
            s.tables.get_mut(&name).unwrap().partition_by = Some(pbps_model::PartitionBy {
                strategy: Default::default(),
                columns: vec!["a".into()],
                external: false,
            });
            let mut part = Table {
                partition_of: Some(pbps_model::PartitionOf {
                    parent: name,
                    bound: pbps_model::PartitionBound::Default,
                    columns: Default::default(),
                }),
                ..Default::default()
            };
            if own {
                part.checks.insert(
                    "own".into(),
                    pbps_model::CheckConstraint {
                        expression: "a > 0".into(),
                    },
                );
                part.part_descriptions
                    .checks
                    .insert("own".into(), "its own".into());
            }
            s.tables.insert("app.t_1".parse().unwrap(), part);
            s
        };
        let changes = plan(&DescribingDialect, &parent(false), &parent(true), &[]);
        assert_eq!(
            comments(&changes),
            [("app.t_1#Check own".to_owned(), Some("its own".to_owned()))],
            "{changes:?}"
        );
    }

    /// A detach turns what a partition took from its parent into the table's own and keeps its
    /// comment, which no read of the partition held, nor its columns' (#3284). Whatever the
    /// detached table declares on them is written, an empty text too. Negatives: no
    /// `description` plans nothing, and the partition's own check, whose comment its read held,
    /// is written only where the declaration differs from it.
    #[test]
    fn a_detach_writes_every_declared_comment_the_partitions_read_did_not_hold() {
        let name: TableName = "app.t".parse().unwrap();
        let parent_name: TableName = "app.p".parse().unwrap();
        let mut whole = constrained("a", None, None);
        let ordinary = whole.tables.get_mut(&name).unwrap();
        ordinary.indexes.insert(
            "ix".into(),
            pbps_model::Index {
                columns: vec![pbps_model::IndexColumn::column("b")],
                include: Vec::new(),
                unique: false,
                filter: None,
                method: Default::default(),
                storage_parameters: Default::default(),
                filegroup: None,
            },
        );
        let own_check = pbps_model::CheckConstraint {
            expression: "b > 0".into(),
        };
        let mut parent = ordinary.clone();
        parent.partition_by = Some(pbps_model::PartitionBy {
            external: false,
            columns: vec!["a".into()],
            strategy: Default::default(),
        });
        ordinary.checks.insert("own".into(), own_check.clone());
        let parts: Vec<(Part, Option<&str>)> = CONSTRAINTS
            .into_iter()
            .chain([(Part::Index, Some("ix"))])
            .collect();
        // The partition and, from the same tables, the table it is declared as once detached.
        let sides = |held: Option<&str>| {
            let mut partition = Table {
                partition_of: Some(pbps_model::PartitionOf {
                    parent: parent_name.clone(),
                    bound: pbps_model::PartitionBound::Default,
                    columns: Default::default(),
                }),
                ..Default::default()
            };
            partition.checks.insert("own".into(), own_check.clone());
            if let Some(held) = held {
                partition
                    .part_descriptions
                    .checks
                    .insert("own".into(), held.into());
            }
            let mut base = whole.clone();
            base.tables.insert(name.clone(), partition);
            base.tables.insert(parent_name.clone(), parent.clone());
            let mut detached = whole.clone();
            detached.tables.insert(parent_name.clone(), parent.clone());
            (base, detached)
        };
        let run = |base: &Schema, declared: &Schema| {
            let changes = plan(&DescribingDialect, base, declared, &[]);
            let detaches = |c: &Change| {
                matches!(
                    c,
                    Change::Partition(PartitionChange::DetachPartition { .. })
                )
            };
            assert!(changes.iter().any(detaches), "{changes:?}");
            comments(&changes)
        };

        let (base, undeclared) = sides(None);
        assert!(run(&base, &undeclared).is_empty());

        for (text, written) in [("", None), ("new", Some("new"))] {
            let (base, mut declared) = sides(None);
            for &(part, part_name) in &parts {
                describe(&mut declared, part, part_name, text);
            }
            let table = declared.tables.get_mut(&name).unwrap();
            table.columns.get_mut("b").unwrap().description = Some(text.into());
            let mut expected: Vec<_> = parts
                .iter()
                .map(|&(part, part_name)| on_part(part, part_name))
                .chain(["app.t.b".to_owned()])
                .map(|on| (on, written.map(str::to_owned)))
                .collect();
            expected.sort();
            assert_eq!(run(&base, &declared), expected);
        }

        for (held, text, written) in [
            (None, "", None),
            (Some("kept"), "kept", None),
            (Some("kept"), "", Some(None)),
            (None, "new", Some(Some("new".to_owned()))),
        ] {
            let (base, mut declared) = sides(held);
            describe(&mut declared, Part::Check, Some("own"), text);
            let expected: Vec<_> = written
                .into_iter()
                .map(|text| (on_part(Part::Check, Some("own")), text))
                .collect();
            assert_eq!(run(&base, &declared), expected, "{held:?} {text:?}");
        }
    }

    /// An index's comment never decides whether a table's shape is admissible (DEC-2729.2): a
    /// table with a commented index of its own attaches, and a partition whose own index keeps its
    /// comment detaches, managed or not. A comment held as declared is not written again; an edited
    /// one is written once. Negative: a shape that is not admissible is refused beside the same
    /// comment.
    #[test]
    fn an_index_comment_never_refuses_an_attach_or_a_detach() {
        use pbps_model::{
            Clustered, Index, IndexColumn, PartitionBound, PartitionBy, PartitionChange,
        };
        let name: TableName = "app.t".parse().unwrap();
        let parent_name: TableName = "app.p".parse().unwrap();
        let columns: IndexMap<_, _> = [("a".into(), column(None))].into_iter().collect();
        let parent = Table {
            columns: columns.clone(),
            partition_by: Some(PartitionBy {
                external: false,
                columns: vec!["a".into()],
                strategy: Default::default(),
            }),
            ..Default::default()
        };
        let tree = |mut t: Table, comment: Option<&str>| {
            t.indexes.insert(
                "ix".into(),
                Index {
                    columns: vec![IndexColumn::column("a")],
                    include: Vec::new(),
                    unique: false,
                    filter: None,
                    method: Default::default(),
                    storage_parameters: Default::default(),
                    filegroup: None,
                },
            );
            if let Some(text) = comment {
                t.part_descriptions.indexes.insert("ix".into(), text.into());
            }
            let mut s = Schema::default();
            s.tables.insert(parent_name.clone(), parent.clone());
            s.tables.insert(name.clone(), t);
            s
        };
        let ordinary = Table {
            columns: columns.clone(),
            ..Default::default()
        };
        let partition = Table {
            partition_of: Some(pbps_model::PartitionOf {
                parent: parent_name.clone(),
                bound: PartitionBound::Default,
                columns: Default::default(),
            }),
            ..Default::default()
        };
        let moves = |changes: &[Change]| {
            changes
                .iter()
                .filter(|c| {
                    matches!(
                        c,
                        Change::Partition(
                            PartitionChange::AttachPartition { .. }
                                | PartitionChange::DetachPartition { .. }
                        )
                    )
                })
                .count()
        };
        for (held, declared, written) in [
            (Some("own"), Some("own"), None),
            (Some("own"), None, None),
            (None, Some("new"), Some("new")),
            (Some("own"), Some("new"), Some("new")),
        ] {
            for (from, to) in [(&ordinary, &partition), (&partition, &ordinary)] {
                let changes = plan(
                    &DescribingDialect,
                    &tree(from.clone(), held),
                    &tree(to.clone(), declared),
                    &[],
                );
                assert_eq!(moves(&changes), 1, "{held:?} {declared:?}");
                let expected: Vec<_> = written
                    .into_iter()
                    .map(|text: &str| ("app.t#Index ix".to_owned(), Some(text.to_owned())))
                    .collect();
                assert_eq!(comments(&changes), expected, "{held:?} {declared:?}");
            }
        }
        // Negative: a setting neither shape takes, beside the same comment.
        for (from, to, said) in [
            (
                &ordinary,
                &partition,
                "holds a setting a partition does not",
            ),
            (&partition, &ordinary, "declares a setting or `data:`"),
        ] {
            let (mut from, mut to) = (from.clone(), to.clone());
            let heap = if from.partition_of.is_none() {
                &mut from
            } else {
                &mut to
            };
            heap.clustered = Some(Clustered::Heap);
            let (base, declared) = (tree(from, Some("own")), tree(to, Some("own")));
            let base_ids = crate::resolve(&base, &IdsFile::default(), &[], &ctx())
                .unwrap()
                .ids;
            let declared_ids = crate::resolve(&declared, &base_ids, &[], &ctx())
                .unwrap()
                .ids;
            let errors = diff(
                Side {
                    schema: &base,
                    ids: &base_ids,
                },
                Side {
                    schema: &declared,
                    ids: &declared_ids,
                },
                &DescribingDialect,
                &Hints::default(),
            )
            .expect_err("the shape is not admissible")
            .iter()
            .map(ToString::to_string)
            .collect::<String>();
            assert!(errors.contains(said), "{errors}");
        }
    }

    const TYPE: &str = "app.t";

    fn enumeration(values: &[&str], own: Option<&str>) -> Schema {
        let mut schema = Schema::default();
        schema.insert_type(
            TYPE.parse().unwrap(),
            ManagedType::Enum {
                values: values.iter().map(|v| (*v).to_owned()).collect(),
            },
            pbps_model::TypeDescriptions {
                description: own.map(Into::into),
                ..Default::default()
            },
        );
        schema
    }

    /// A domain over `int` with one check `c` of `expression`.
    fn domain(expression: &str, own: Option<&str>, check: Option<&str>) -> Schema {
        let mut descriptions = pbps_model::TypeDescriptions {
            description: own.map(Into::into),
            ..Default::default()
        };
        if let Some(text) = check {
            descriptions.checks.insert("c".into(), text.into());
        }
        let mut schema = Schema::default();
        schema.insert_type(
            TYPE.parse().unwrap(),
            ManagedType::Domain {
                base: "int".parse().unwrap(),
                not_null: false,
                default: None,
                checks: [("c".into(), expression.to_owned())].into(),
                collation: None,
            },
            descriptions,
        );
        schema
    }

    fn said(object: &str, text: Option<&str>) -> (String, Option<String>) {
        (object.to_owned(), text.map(str::to_owned))
    }

    fn typed(base: &Schema, declared: &Schema) -> Vec<Change> {
        plan(&DescribingDialect, base, declared, &[])
    }

    fn sets(c: &Change) -> bool {
        matches!(
            c,
            Change::TableProperty(TablePropertyChange::SetComment { .. })
        )
    }

    /// A type's and a domain check's comment is set, changed and cleared, and one that
    /// is not declared is left alone (#2729). Negatives: the same text, and `""` where
    /// there is none, plan nothing.
    #[test]
    fn a_standing_types_comment_is_managed_only_where_declared() {
        let own = |held, want| {
            comments(&typed(
                &enumeration(&["a"], held),
                &enumeration(&["a"], want),
            ))
        };
        assert_eq!(own(None, Some("new")), [said(TYPE, Some("new"))]);
        assert_eq!(own(Some("old"), Some("new")), [said(TYPE, Some("new"))]);
        assert_eq!(own(Some("old"), Some("")), [said(TYPE, None)]);
        for (held, want) in [
            (Some("old"), None),
            (Some("old"), Some("old")),
            (None, Some("")),
        ] {
            assert!(own(held, want).is_empty(), "{held:?} {want:?}");
        }
        let on = |held_own, held, want_own, want| {
            comments(&typed(
                &domain("VALUE > 0", held_own, held),
                &domain("VALUE > 0", want_own, want),
            ))
        };
        let check = "app.t#c";
        assert_eq!(on(None, None, None, Some("x")), [said(check, Some("x"))]);
        assert_eq!(on(None, Some("x"), None, Some("")), [said(check, None)]);
        assert_eq!(on(None, None, Some("d"), None), [said(TYPE, Some("d"))]);
        for (held, want) in [(Some("x"), None), (Some("x"), Some("x")), (None, Some(""))] {
            assert!(on(None, held, None, want).is_empty(), "{held:?} {want:?}");
        }
        // A new label keeps the type, so there is nothing to write again.
        let grown = typed(
            &enumeration(&["a"], Some("kept")),
            &enumeration(&["a", "b"], Some("kept")),
        );
        assert!(
            !grown.is_empty() && comments(&grown).is_empty(),
            "{grown:?}"
        );
    }

    /// A created type and an added domain check get their declared comment after the
    /// step that makes them. Negatives: `""` writes nothing on a new one.
    #[test]
    fn a_new_type_and_a_readded_domain_check_get_their_comment() {
        let created = typed(
            &Schema::default(),
            &domain("VALUE > 0", Some("d"), Some("x")),
        );
        assert_eq!(
            comments(&created),
            [said(TYPE, Some("d")), said("app.t#c", Some("x"))]
        );
        let first = position(&created, sets);
        assert!(
            position(&created, |c| matches!(c, Change::Type(_))) < first,
            "{created:?}"
        );
        let silent = typed(&Schema::default(), &domain("VALUE > 0", Some(""), Some("")));
        assert!(comments(&silent).is_empty(), "{silent:?}");

        // A changed expression drops the check and adds it again: the comment goes.
        let again = |want| {
            typed(
                &domain("VALUE > 0", Some("d"), Some("x")),
                &domain("VALUE > 1", Some("d"), want),
            )
        };
        let changes = again(Some("x"));
        assert_eq!(comments(&changes), [said("app.t#c", Some("x"))]);
        let tighten = position(&changes, |c| {
            matches!(
                c,
                Change::TypeValue(TypeValueChange::AlterDomain {
                    half: DomainHalf::Tighten,
                    ..
                })
            )
        });
        assert!(tighten < position(&changes, sets), "{changes:?}");
        for silent in [None, Some("")] {
            assert!(comments(&again(silent)).is_empty(), "{silent:?}");
        }
    }

    /// A rebuilt enum's declared comment is written after the swap even when it is the
    /// one the base holds, since an offline script has not read what the swap carries;
    /// `""` clears what it carries. Negative: an undeclared comment is the swap's alone.
    #[test]
    fn a_rebuilt_types_declared_comment_is_written_after_the_swap() {
        let rebuilt = |want| {
            typed(
                &enumeration(&["a", "b"], Some("same")),
                &enumeration(&["a"], want),
            )
        };
        let swap = |c: &Change| {
            matches!(
                c,
                Change::TypeValue(TypeValueChange::EnumRebuild {
                    step: EnumRebuildStep::Swap { .. },
                    ..
                })
            )
        };
        for (want, text) in [(Some("same"), Some("same")), (Some(""), None)] {
            let changes = rebuilt(want);
            assert_eq!(comments(&changes), [said(TYPE, text)], "{changes:?}");
            assert!(
                position(&changes, swap) < position(&changes, sets),
                "{changes:?}"
            );
        }
        let silent = rebuilt(None);
        assert!(silent.iter().any(swap), "{silent:?}");
        assert!(comments(&silent).is_empty(), "{silent:?}");
    }

    /// A rename keeps a type's comment, and a rename beside an edit plans the edit under
    /// the new name. A dialect that holds no descriptions plans none.
    #[test]
    fn a_renamed_type_keeps_its_comment() {
        let renamed = |want| {
            let mut declared = enumeration(&["a"], Some(want));
            let name: TypeRef = TYPE.parse().unwrap();
            let to: TypeRef = "app.u".parse().unwrap();
            let definition = declared.types.remove(&name).unwrap();
            let descriptions = declared.type_descriptions.remove(&name).unwrap();
            declared.insert_type(to.clone(), definition, descriptions);
            plan(
                &DescribingDialect,
                &enumeration(&["a"], Some("old")),
                &declared,
                &[Intent::RenameType { from: name, to }],
            )
        };
        let kept = renamed("old");
        assert!(!kept.is_empty() && comments(&kept).is_empty(), "{kept:?}");
        assert_eq!(comments(&renamed("new")), [said("app.u", Some("new"))]);
        let none = plan(
            &MinimalDialect,
            &enumeration(&["a"], None),
            &enumeration(&["a"], Some("x")),
            &[],
        );
        assert!(none.is_empty(), "{none:?}");
    }

    /// The plan's note counts the comments on declared types and domain checks that no
    /// declaration manages. Negatives: a declared one, an empty one, and a type or check
    /// that is not declared.
    #[test]
    fn undeclared_comments_on_types_are_counted() {
        let live = domain("VALUE > 0", Some("d"), Some("x"));
        let count = |own, check| counted(&live, &domain("VALUE > 0", own, check));
        assert_eq!(count(None, None), 2);
        assert_eq!(count(Some("other"), None), 1);
        assert_eq!(count(None, Some("")), 1);
        assert_eq!(count(Some(""), Some("other")), 0);
        assert_eq!(counted_apart(&live, &Schema::default()), 0);
        let empty = domain("VALUE > 0", Some(""), Some(""));
        assert_eq!(counted(&empty, &domain("VALUE > 0", None, None)), 0);
        let mut unchecked = domain("VALUE > 0", Some("d"), None);
        if let Some(ManagedType::Domain { checks, .. }) =
            unchecked.types.get_mut(&TYPE.parse().unwrap())
        {
            checks.clear();
        }
        assert_eq!(counted(&live, &unchecked), 0);
    }

    /// A renamed type's comments are under its old name in the database, and still counted:
    /// an enum's own and a domain check's. Negative: a declared one on the renamed type.
    #[test]
    fn undeclared_comments_on_a_renamed_type_are_counted() {
        let to: TypeRef = "app.u".parse().unwrap();
        let count = |live: &Schema, mut declared: Schema| {
            let from: TypeRef = TYPE.parse().unwrap();
            let definition = declared.types.remove(&from).unwrap();
            let descriptions = declared.type_descriptions.remove(&from).unwrap_or_default();
            declared.insert_type(to.clone(), definition, descriptions);
            let intent = Intent::RenameType {
                from,
                to: to.clone(),
            };
            counted_after(live, &declared, &[intent])
        };
        let live = enumeration(&["a"], Some("held"));
        assert_eq!(count(&live, enumeration(&["a"], None)), 1);
        assert_eq!(count(&live, enumeration(&["a"], Some("said"))), 0);

        let live = domain("VALUE > 0", Some("d"), Some("x"));
        assert_eq!(count(&live, domain("VALUE > 0", None, None)), 2);
        assert_eq!(count(&live, domain("VALUE > 0", Some("said"), None)), 1);
        assert_eq!(
            count(&live, domain("VALUE > 0", Some("said"), Some("y"))),
            0
        );
    }
}
