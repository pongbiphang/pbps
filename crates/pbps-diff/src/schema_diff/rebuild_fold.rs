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
//!
//! A rebuild is planned only where the plan leaves its table's name and columns
//! as they are ([`refuse_beside_columns`], DEC-2950.42).

use super::*;
use pbps_model::{Column, DEFAULT_REBUILD_MAX_ROWS, RowidColumns, ValueSource};

/// Adds the head of each rebuild the changes ask for. The parts stay where they
/// are; [`gather`] moves them behind it once the plan is sorted. `identity` is
/// the differ's own index of the declarations' identities.
pub(super) fn add_heads(
    base: Side<'_>,
    declared: Side<'_>,
    identity: &pbps_model::IdsIndex<'_>,
    dialect: &(impl Dialect + ?Sized),
    hints: &Hints,
    changes: &mut Vec<Change>,
) {
    let asked: Vec<_> = asked(dialect, changes.iter())
        .into_keys()
        .cloned()
        .collect();
    // Read once, for each table to look itself up in.
    let moving: BTreeSet<TableName> = changes.iter().filter_map(moved).cloned().collect();
    for name in asked {
        // Refused by `refuse_beside_columns`, where this is a plan.
        if moving.contains(&name) {
            continue;
        }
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
        let uid = uid.clone();
        let before = comparable(stood.clone(), dialect);
        let mut after = comparable(declares.clone(), dialect);
        keep_key_name(&before, &mut after);
        let rowid =
            RowidColumns::between(dialect.rowid_column(&before), dialect.rowid_column(&after));
        changes.push(Change::Table(TableChange::RebuildTable {
            uid,
            name,
            before: Box::new(before),
            after: Box::new(after),
            layout: Box::new(facts.layout.clone()),
            statistics: facts.statistics,
            max_rows: DEFAULT_REBUILD_MAX_ROWS,
            rowid,
        }));
    }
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

/// The table whose columns, column names or own name `change` moves, under the
/// name the plan declares.
fn moved(change: &Change) -> Option<&TableName> {
    if let Change::Column(
        ColumnChange::AddColumn { table, .. } | ColumnChange::RenameColumn { table, .. },
    ) = change
    {
        return Some(table);
    }
    if let Change::Column(ColumnChange::DropColumn { column, .. }) = change {
        return Some(&column.table);
    }
    if let Change::Table(TableChange::RenameTable { to, .. }) = change {
        return Some(to);
    }
    None
}

/// A rebuild writes the whole table again from the declared text, so what that
/// text binds moves with any name or column the same plan moves, and SQLite says
/// nothing of it. It is planned only where they stand, and each other plan is
/// refused with the plans that make the same difference (DEC-2950.42).
///
/// Asked of the changes and the two schemas alone, so that an offline plan and a
/// connected one answer alike; and of a plan, never of a comparison, which
/// writes nothing.
pub(super) fn refuse_beside_columns(
    base: Side<'_>,
    declared: Side<'_>,
    dialect: &(impl Dialect + ?Sized),
    planned: &[PlannedChange],
) -> Vec<DiffError> {
    let changes = || planned.iter().map(|p| &p.change);
    let asked = asked(dialect, changes());
    if asked.is_empty() {
        return Vec::new();
    }
    // Of each table something asks a rebuild of: what moves, and the rest.
    let mut tables: BTreeMap<&TableName, (Vec<&Change>, Vec<&Change>)> = BTreeMap::new();
    for change in changes() {
        let moving = moved(change);
        if let Some(table) = moving.or_else(|| change.table())
            && asked.contains_key(table)
        {
            let (moves, rest) = tables.entry(table).or_default();
            if moving.is_some() { moves } else { rest }.push(change);
        }
    }
    tables.retain(|_, (moves, _)| !moves.is_empty());
    if tables.is_empty() {
        return Vec::new();
    }
    let identity = declared.ids.index();
    tables
        .into_iter()
        .filter_map(|(table, (moves, rest))| {
            let (_, base_name) = standing(base, &identity, table)?;
            Some(DiffError::RebuildBesideColumns {
                table: table.clone(),
                why: why_beside(base.schema.tables.get(base_name), &moves, &rest, dialect),
            })
        })
        .collect()
}

/// What `moves` are, and the plans that make the same difference. Where a column
/// change can be made only by a rebuild, or only beside one, that rebuild is not
/// built; otherwise the plan is two.
fn why_beside(
    stood: Option<&Table>,
    moves: &[&Change],
    rest: &[&Change],
    dialect: &(impl Dialect + ?Sized),
) -> String {
    let fold = |column: &ColumnName| dialect.fold_ident(column.raw()).into_owned();
    let mut added = BTreeSet::new();
    let mut dropped = BTreeSet::new();
    for change in moves {
        if let Change::Column(ColumnChange::AddColumn { name, .. }) = change {
            added.insert(fold(name));
        } else if let Change::Column(ColumnChange::DropColumn { column, .. }) = change {
            dropped.insert(fold(&column.name));
        }
    }
    // The columns a key or a unique constraint of this plan takes, and the ones
    // that one holds already.
    let mut taken = BTreeSet::new();
    for change in rest {
        if let Change::Constraint(ConstraintChange::AddUnique { constraint, .. }) = change {
            taken.extend(constraint.columns.iter().map(fold));
        } else if let Change::Constraint(ConstraintChange::SetPrimaryKey {
            to: Some(key), ..
        }) = change
        {
            taken.extend(key.columns.iter().map(fold));
        }
    }
    let held: BTreeSet<_> = stood
        .into_iter()
        .flat_map(|table| {
            let key = table.primary_key.iter().flat_map(|key| &key.columns);
            key.chain(table.unique.values().flat_map(|u| &u.columns))
        })
        .map(fold)
        .collect();

    // Nothing can stand where a table's only column is replaced.
    let sole = stood.is_some_and(|table| table.columns.len() == 1);
    let mut said = Vec::new();
    let mut routes = Vec::new();
    for change in moves {
        if let Change::Column(ColumnChange::AddColumn { name, .. }) = change {
            let shown = name.shown();
            said.push(format!("add the column `{shown}`"));
            if sole && dropped.contains(&fold(name)) {
                continue;
            }
            if dialect.needs_table_rebuild(change) {
                routes.push(if dialect.needs_table_rebuild(&bare(change)) {
                    format!("no statement adds a column named `{shown}`, so give it another name")
                } else {
                    format!(
                        "add `{shown}` nullable and with no default in one plan, and change it in \
                         the next; the rows already there keep NULL"
                    )
                });
            } else if taken.contains(&fold(name)) && !dropped.contains(&fold(name)) {
                routes.push(format!(
                    "make two plans: the column `{shown}` first, then the constraint that holds it"
                ));
            }
        } else if let Change::Column(ColumnChange::DropColumn { column, .. }) = change {
            let shown = column.name.shown();
            said.push(format!("drop the column `{shown}`"));
            if dialect.needs_table_rebuild(change) {
                routes.push(format!("no statement drops a column named `{shown}`"));
                continue;
            }
            if held.contains(&fold(&column.name)) {
                routes.push(format!(
                    "make two plans: drop the constraint that holds `{shown}` first, then the column"
                ));
            }
            if added.contains(&fold(&column.name)) {
                routes.push(if sole {
                    format!("`{shown}` is the table's only column, so no plan can drop it first")
                } else {
                    format!("make two plans: drop `{shown}` first, then add it")
                });
            }
        } else if let Change::Column(ColumnChange::RenameColumn { from, to, .. }) = change {
            said.push(format!(
                "rename the column `{}` to `{}`",
                from.shown(),
                to.shown()
            ));
        } else if let Change::Table(TableChange::RenameTable { from, .. }) = change {
            said.push(format!("rename the table from `{}`", from.shown()));
        }
    }
    let said = said.join(", ");
    if !routes.is_empty() {
        return format!(
            "the plan would {said}, and the table rebuild that would write that is not built yet: \
             {}",
            routes.join("; ")
        );
    }
    let mut needing: Vec<String> = Vec::new();
    for change in rest {
        let words = change_in_words(change);
        if dialect.needs_table_rebuild(change) && !needing.contains(&words) {
            needing.push(words);
        }
    }
    // A constraint the rebuild removes may hold the column the plan drops.
    let removes = rest.iter().any(|change| {
        dialect.needs_table_rebuild(change) && matches!(change, Change::Constraint(_))
    });
    let order = if removes && !dropped.is_empty() {
        "the other changes first, then the column change"
    } else {
        // Never the other way round: what else the plan adds may name the new
        // column or the new name.
        "the column change first, then the rest"
    };
    format!(
        "the plan would {said}, beside what needs the table rebuilt ({}), and a rebuild is planned \
         only where the table keeps its name and its columns; make two plans, {order}",
        needing.join(", ")
    )
}

/// `change`, an added column, with nothing asked of the rows already there.
fn bare(change: &Change) -> Change {
    let mut bare = change.clone();
    if let Change::Column(ColumnChange::AddColumn { column, .. }) = &mut bare {
        column.nullable = true;
        column.value_source = ValueSource::None;
    }
    bare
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
