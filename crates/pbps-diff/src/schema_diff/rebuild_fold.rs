//! Folding a table's changes into one table rebuild (#2950 item 8,
//! DEC-2950.33).
//!
//! Where the dialect names a change it has no statement for
//! ([`Dialect::needs_table_rebuild`]), the plan gets one
//! `TableChange::RebuildTable` for the table, and every change of that table a
//! rebuild performs stands behind it as its parts: listed and classed on their
//! own, written by the rebuild. Nothing here names an engine.
//!
//! What a rebuild writes back that the model does not hold is read from the
//! database and handed in ([`Hints::rebuilds`], DEC-3291.5). A table with no
//! entry is left as the changes found it, so the engine refuses them by name:
//! an offline plan writes no rebuild.

use super::*;
use pbps_model::{Column, DEFAULT_REBUILD_MAX_ROWS, RowidColumns};

/// Adds the head of each rebuild the changes ask for. The parts stay where they
/// are; [`gather`] moves them behind it once the plan is sorted. `identity` is
/// the differ's own index of the declarations' identities.
pub(super) fn add_heads(
    base: Side<'_>,
    declared: Side<'_>,
    identity: &pbps_model::IdsIndex<'_>,
    renames: &Renames,
    dialect: &(impl Dialect + ?Sized),
    hints: &Hints,
    changes: &mut Vec<Change>,
) -> Vec<DiffError> {
    let mut errs = Vec::new();
    let asked: Vec<_> = asked(dialect, changes.iter())
        .into_keys()
        .cloned()
        .collect();
    // Read once, for each head to look itself up in.
    let renaming: BTreeSet<TableName> = changes
        .iter()
        .filter_map(|change| {
            if let Change::Column(ColumnChange::RenameColumn { table, .. }) = change {
                Some(table.clone())
            } else {
                None
            }
        })
        .collect();
    for name in asked {
        let Some((uid, base_name)) = standing(base, identity, &name) else {
            continue;
        };
        let (Some(facts), Some(stood), Some(declares)) = (
            hints.rebuilds.get(uid),
            base.schema.tables.get(base_name),
            declared.schema.tables.get(&name),
        ) else {
            continue;
        };
        let (uid, base_name) = (uid.clone(), base_name.clone());
        let before = match as_renamed(stood, &base_name, renames) {
            Ok(before) => before,
            Err(column) => {
                errs.push(DiffError::RebuildAfterRename {
                    table: name,
                    column,
                });
                continue;
            }
        };
        let before = comparable(before, dialect);
        let mut after = comparable(declares.clone(), dialect);
        keep_key_name(&before, &mut after);
        let rowid = RowidColumns::between(
            dialect.rowid_column(&before),
            dialect.rowid_column(&after),
            |column| {
                identity
                    .column_uid(&name.column(column.raw()))
                    .is_some_and(|uid| base.ids.columns.contains_key(uid))
            },
        );
        let renamed = renaming.contains(&name);
        changes.push(Change::Table(TableChange::RebuildTable {
            uid,
            name,
            before: Box::new(before),
            after: Box::new(after),
            layout: Box::new(facts.layout.clone()),
            statistics: facts.statistics,
            max_rows: DEFAULT_REBUILD_MAX_ROWS,
            rowid,
            renamed,
        }));
    }
    errs
}

/// The tables `changes` hold a change of that the dialect has no statement for,
/// each with the first such change. Nothing of the schema is read for it, so an
/// offline plan and a connected one answer alike.
pub(crate) fn asked<'c>(
    dialect: &(impl Dialect + ?Sized),
    changes: impl Iterator<Item = &'c Change>,
) -> BTreeMap<&'c TableName, &'c Change> {
    let mut asked = BTreeMap::new();
    for change in changes {
        if dialect.needs_table_rebuild(change)
            && let Some(table) = change.table()
        {
            asked.entry(table).or_insert(change);
        }
    }
    asked
}

/// The identity of the declared table `name` and the name it has in the base. A
/// table the plan creates has none there: what is asked of it is written inside
/// its `CREATE`.
fn standing<'a>(
    base: Side<'a>,
    identity: &pbps_model::IdsIndex<'a>,
    name: &TableName,
) -> Option<(&'a Uid, &'a TableName)> {
    let uid = identity.table_uid(name)?;
    Some((uid, base.ids.tables.get(uid)?))
}

/// The tables whose changes need a rebuild that `planned` does not hold, each
/// with the first such change in words. A plan made with no facts about a
/// database, as an offline one is, holds none, and could not be carried out.
pub fn unplanned_rebuilds(
    base: Side<'_>,
    declared: Side<'_>,
    dialect: &(impl Dialect + ?Sized),
    planned: &[PlannedChange],
) -> Vec<(TableName, String)> {
    let mut asked = asked(dialect, planned.iter().map(|p| &p.change));
    for p in planned {
        if let Some((_, name)) = head(&p.change) {
            asked.remove(name);
        }
    }
    // Indexing the identities costs what the schema holds, so it is done only
    // where something asks.
    if asked.is_empty() {
        return Vec::new();
    }
    let identity = declared.ids.index();
    asked
        .into_iter()
        .filter(|(table, _)| standing(base, &identity, table).is_some())
        .map(|(table, change)| (table.clone(), change_in_words(change)))
        .collect()
}

/// `table` as the plan's renames leave it, its columns in the order they stood
/// in: the rebuild runs after them. `Err` names a column that is renamed onto a
/// name another column still holds then, which the plan drops.
fn as_renamed(
    table: &Table,
    base_name: &TableName,
    renames: &Renames,
) -> Result<Table, ColumnName> {
    let mut renamed = renames.apply(table, base_name).into_owned();
    // `Renames::apply` follows references; a column's own key is not one.
    let columns = std::mem::take(&mut renamed.columns);
    for (name, column) in columns {
        let name = renames.column(base_name, &name);
        if renamed.columns.insert(name.clone(), column).is_some() {
            return Err(name);
        }
    }
    Ok(renamed)
}

/// `table` as a rebuild carries it: every type in the spelling the changes use,
/// so that the parts replayed onto the one make the other, and nothing a rebuild
/// does not write, the declared rows and the parts' comments.
fn comparable(mut table: Table, dialect: &(impl Dialect + ?Sized)) -> Table {
    for Column { ty, .. } in table.columns.values_mut() {
        if let Ok(normal) = dialect.normalize_type(ty) {
            *ty = normal;
        }
    }
    table.data = None;
    table.part_descriptions = Default::default();
    table
}

/// A declaration that leaves the primary key unnamed matches the name the
/// database holds, which is why no change is planned for it: the rebuild writes
/// that name back and does not drop it.
fn keep_key_name(before: &Table, after: &mut Table) {
    if let (Some(stored), Some(declared)) = (&before.primary_key, &mut after.primary_key)
        && declared.name.is_none()
        && declared.columns == stored.columns
    {
        declared.name.clone_from(&stored.name);
    }
}

fn head(change: &Change) -> Option<(&Uid, &TableName)> {
    if let Change::Table(TableChange::RebuildTable { uid, name, .. }) = change {
        Some((uid, name))
    } else {
        None
    }
}

/// Moves each rebuild's parts right behind its head, in the order the sort gave
/// them, which is the order they apply in; and puts the rebuilds oldest table
/// first, so that rebuilding leaves the order the tables were made in as it was
/// (DEC-3291.3); [`place`] moves one later where a name has to be freed first.
pub(super) fn gather(
    planned: Vec<PlannedChange>,
    dialect: &(impl Dialect + ?Sized),
    hints: &Hints,
) -> Vec<PlannedChange> {
    let rebuilt: BTreeMap<TableName, u64> = planned
        .iter()
        .filter_map(|p| head(&p.change))
        .map(|(uid, name)| {
            let age = hints.rebuilds.get(uid).map_or(u64::MAX, |facts| facts.age);
            (name.clone(), age)
        })
        .collect();
    if rebuilt.is_empty() {
        return planned;
    }
    let mut at = None;
    let mut rest = Vec::new();
    let mut blocks: BTreeMap<(u64, TableName), (Vec<PlannedChange>, Vec<PlannedChange>)> =
        BTreeMap::new();
    for p in planned {
        let table = p.change.table().and_then(|t| rebuilt.get_key_value(t));
        let is_head = head(&p.change).is_some();
        match table {
            Some((name, age)) if is_head || dialect.rebuild_performs(&p.change) => {
                let (heads, parts) = blocks.entry((*age, name.clone())).or_default();
                if is_head {
                    at.get_or_insert(rest.len());
                    heads.push(p);
                } else {
                    parts.push(p);
                }
            }
            Some(_) | None => rest.push(p),
        }
    }
    let after = rest.split_off(at.unwrap_or(rest.len()));
    for (heads, parts) in blocks.into_values() {
        rest.extend(heads);
        rest.extend(parts);
    }
    rest.extend(after);
    rest
}

/// Moves a rebuild behind the change that frees a name it takes: an index name
/// handed from one rebuilt table to another, or from a table the plan drops
/// (DEC-2950.37). The order given breaks ties, so oldest first stands where no
/// name says otherwise. A block moves whole, since its parts are written only
/// inside it.
///
/// Asked once the renames are in their order: names are read from a plan as it
/// runs, and one out of order holds two things under one name.
pub(super) fn place(
    planned: Vec<PlannedChange>,
    base: Side<'_>,
    declared: Side<'_>,
    dialect: &(impl Dialect + ?Sized),
) -> (Vec<PlannedChange>, Option<DiffError>) {
    if !planned.iter().any(|p| head(&p.change).is_some()) {
        return (planned, None);
    }
    let names = match crate::order::slots::handovers(
        &planned,
        base,
        declared,
        dialect,
        &Default::default(),
    ) {
        Ok(names) => names,
        Err(why) => return (planned, Some(DiffError::RebuildOrder { why })),
    };
    // A block is ordered as its head: every edge of a part is the head's.
    let heads = dialect.rebuild_heads(&planned);
    let of = |at: usize| heads[at].unwrap_or(at);
    let mut order = crate::order::Schedule::new(planned.len());
    for edge in names.constraints() {
        if of(edge.before) != of(edge.after) {
            order.edge(of(edge.before), of(edge.after), edge.source, edge.reason);
        }
    }
    let sequence = match order.sequence() {
        Ok(sequence) => sequence,
        Err(refusal) => {
            let why = format!(
                "{}. Drop one of the names they hand on in a plan of its own, and give it to its \
                 new holder in the next",
                refusal.describe(&ChangeSet {
                    changes: planned.clone()
                })
            );
            return (planned, Some(DiffError::RebuildOrder { why }));
        }
    };
    let mut blocks = vec![Vec::new(); planned.len()];
    for (at, change) in planned.into_iter().enumerate() {
        blocks[of(at)].push(change);
    }
    let placed = sequence
        .into_iter()
        .flat_map(|at| std::mem::take(&mut blocks[at]))
        .collect();
    (placed, None)
}

/// Refuses a plan in which a change a rebuild performs does not stand in that
/// rebuild's block, where it would be written on its own, before the copy or
/// after it. Asked of the finished order.
pub(super) fn check_blocks(
    planned: &[PlannedChange],
    dialect: &(impl Dialect + ?Sized),
    errs: &mut Vec<DiffError>,
) {
    let rebuilt: BTreeMap<&TableName, usize> = planned
        .iter()
        .enumerate()
        .filter_map(|(at, p)| head(&p.change).map(|(_, name)| (name, at)))
        .collect();
    if rebuilt.is_empty() {
        return;
    }
    let heads = dialect.rebuild_heads(planned);
    for (at, p) in planned.iter().enumerate() {
        let Some(table) = p.change.table() else {
            continue;
        };
        if let Some(head) = rebuilt.get(table)
            && dialect.rebuild_performs(&p.change)
            && heads.get(at).copied().flatten() != Some(*head)
        {
            errs.push(DiffError::RebuildSplit {
                table: table.clone(),
                change: change_in_words(&p.change),
            });
        }
    }
}

#[cfg(test)]
#[path = "rebuild_fold_tests.rs"]
mod tests;
