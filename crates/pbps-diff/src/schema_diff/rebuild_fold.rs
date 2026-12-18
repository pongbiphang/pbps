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
//! A rebuild is planned only where the plan keeps its table's name and every
//! standing column under its name ([`refuse_beside_columns`], DEC-2950.42). A
//! column `ADD COLUMN` takes may be added beside it (DEC-3544.1).
//!
//! Where all a plan would rebuild for is retypes the dialect can write into the
//! stored definitions ([`Dialect::retype_stored`]), it gets one
//! `TableChange::EditStoredTypes` a table in their place and no rebuild (#3485).

use super::*;
use pbps_model::{Column, DEFAULT_REBUILD_MAX_ROWS, RowidColumns, StoredRetype};

#[cfg(test)]
thread_local! {
    /// The changes the passes of this module have read on this thread.
    static CHANGES_READ: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// `changes` as a pass of this module reads them. Most plans rebuild nothing, so
/// a pass reads them only where that is how it learns there is nothing to do,
/// and every pass reads them through here for one count to hold them to that.
fn read<I: Iterator>(changes: I) -> impl Iterator<Item = I::Item> {
    changes.inspect(|_| {
        #[cfg(test)]
        CHANGES_READ.with(|count| count.set(count.get() + 1));
    })
}

/// Adds the head of each rebuild the changes ask for, and says whether it added
/// one: only then is there a part for [`gather`], [`place`] or [`check_blocks`]
/// to see to. The parts stay where they are; [`gather`] moves them behind their
/// head once the plan is sorted. `identity` is the differ's own index of the
/// declarations' identities.
pub(super) fn add_heads(
    base: Side<'_>,
    declared: Side<'_>,
    identity: &pbps_model::IdsIndex<'_>,
    dialect: &(impl Dialect + ?Sized),
    hints: &Hints,
    changes: &mut Vec<Change>,
) -> bool {
    // A head is written from the facts read of the database. With none, as
    // offline and on an engine that rebuilds no table, no change is read.
    if hints.rebuilds.is_empty() {
        return false;
    }
    let asked: Vec<_> = asked(dialect, changes.iter())
        .into_keys()
        .cloned()
        .collect();
    if asked.is_empty() {
        return false;
    }
    let before = changes.len();
    // A table the plan creates takes what is asked of it inside its `CREATE`,
    // and has no stored text to edit.
    let stored: BTreeSet<&TableName> = asked
        .iter()
        .filter(|name| standing(base, identity, name).is_some())
        .collect();
    // Read once, for each table to look itself up in; and for whether edits of
    // stored text can stand for every rebuild asked. One change anywhere rules
    // that out for all of them, so that a plan is either edits or what it
    // would be with none, and no text is read until nothing has.
    let mut moving: BTreeSet<TableName> = BTreeSet::new();
    let mut editable = !stored.is_empty();
    for change in read(changes.iter()) {
        if let Some(table) = moved(change, dialect) {
            moving.insert(table.clone());
        }
        editable = editable && stands_beside_an_edit(change, dialect, &stored);
    }
    if editable && let Some(edits) = stored_edits(base, identity, dialect, hints, &stored, changes)
    {
        changes.retain(|change| {
            !matches!(change, Change::Column(ColumnChange::AlterColumnType { column, .. })
                if stored.contains(&column.table))
        });
        changes.extend(edits);
        // No rebuild, so no part for a later pass to see to.
        return false;
    }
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
    changes.len() > before
}

/// Whether `change` leaves it possible to edit the stored text of the tables
/// `edited`. A rename anywhere rewrites other stored texts (a parent's rewrites
/// its child's `REFERENCES`), and of an edited table only what writes nothing
/// into that text may stand beside the retypes, or what writes into it after
/// them: the sort puts every edit ahead of the columns a plan adds
/// (DEC-3544.1).
fn stands_beside_an_edit(
    change: &Change,
    dialect: &(impl Dialect + ?Sized),
    edited: &BTreeSet<&TableName>,
) -> bool {
    if matches!(
        change,
        Change::Table(TableChange::RenameTable { .. })
            | Change::Column(ColumnChange::RenameColumn { .. })
    ) {
        return false;
    }
    if !change.table().is_some_and(|table| edited.contains(table)) {
        return true;
    }
    keeps_the_type_alone(change)
        || (matches!(change, Change::Column(ColumnChange::AddColumn { .. }))
            && !dialect.needs_table_rebuild(change))
        || matches!(
            change,
            Change::Column(ColumnChange::SetColumnDeprecated { .. })
                | Change::Index(IndexChange::AddIndex { .. } | IndexChange::DropIndex { .. })
                | Change::Row(_)
                | Change::TableProperty(TablePropertyChange::SetComment { .. })
        )
}

/// Whether `change` retypes a column and says nothing else of it.
fn keeps_the_type_alone(change: &Change) -> bool {
    matches!(
        change,
        Change::Column(ColumnChange::AlterColumnType {
            from_nullable,
            to_nullable,
            from_collation,
            to_collation,
            using: None,
            ..
        }) if from_nullable == to_nullable && from_collation == to_collation
    )
}

/// One edit for each table of `edited`, where every one of them can have all
/// its retypes written into its stored text; `None` where one cannot.
fn stored_edits(
    base: Side<'_>,
    identity: &pbps_model::IdsIndex<'_>,
    dialect: &(impl Dialect + ?Sized),
    hints: &Hints,
    edited: &BTreeSet<&TableName>,
    changes: &[Change],
) -> Option<Vec<Change>> {
    // Each table: its identity, the stored text, and its retypes.
    let mut tables = edited
        .iter()
        .map(|&name| {
            let (uid, _) = standing(base, identity, name)?;
            let text = hints.rebuilds.get(uid)?.text.as_deref()?;
            Some((name, (uid, text, Vec::new())))
        })
        .collect::<Option<BTreeMap<_, _>>>()?;
    for change in read(changes.iter()) {
        let Change::Column(ColumnChange::AlterColumnType {
            uid,
            column,
            from,
            to,
            ..
        }) = change
        else {
            continue;
        };
        if let Some((_, _, retypes)) = tables.get_mut(&column.table) {
            retypes.push(stored_retype(uid, &column.name, from, to));
        }
    }
    tables
        .into_iter()
        .map(|(name, (uid, stored, mut columns))| {
            // By name: the order the retypes were found in follows identities.
            columns.sort_by(|a, b| a.column.cmp(&b.column));
            // Asked once a table, which reads its text once for all of them.
            dialect.retype_stored(stored, &columns)?;
            Some(Change::Table(TableChange::EditStoredTypes {
                uid: uid.clone(),
                name: name.clone(),
                stored: stored.to_owned(),
                columns,
            }))
        })
        .collect()
}

fn stored_retype(
    uid: &Uid,
    column: &ColumnName,
    from: &ColumnType,
    to: &ColumnType,
) -> StoredRetype {
    StoredRetype {
        uid: uid.clone(),
        column: column.clone(),
        from: from.clone(),
        to: to.clone(),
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
    for change in read(changes) {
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
    if asked.is_empty() {
        return Vec::new();
    }
    for p in read(planned.iter()) {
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

/// The table whose standing columns, column names or own name `change` moves,
/// under the name the plan declares. A column `ADD COLUMN` takes is appended
/// and moves none; one that only a rebuild could add counts (DEC-3544.1).
fn moved<'a>(change: &'a Change, dialect: &(impl Dialect + ?Sized)) -> Option<&'a TableName> {
    if let Change::Column(ColumnChange::AddColumn { table, .. }) = change {
        return dialect.needs_table_rebuild(change).then_some(table);
    }
    if let Change::Column(ColumnChange::RenameColumn { table, .. }) = change {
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
/// text binds moves with any name or standing column the same plan moves, and
/// SQLite says nothing of it. It is planned only where they stand, and each
/// other plan is refused (DEC-2950.42). A column appended as `ADD COLUMN` would
/// append it binds what it would bind there, and stands beside (DEC-3544.1).
///
/// Asked of the changes alone, so that an offline plan and a connected one
/// answer alike; and of a plan, never of a comparison, which writes nothing.
pub(super) fn refuse_beside_columns(
    dialect: &(impl Dialect + ?Sized),
    planned: &[PlannedChange],
) -> Vec<DiffError> {
    let changes = || planned.iter().map(|p| &p.change);
    let asked = asked(dialect, changes());
    if asked.is_empty() {
        return Vec::new();
    }
    // Of each table something asks a rebuild of: what moves, and the rest. Only
    // a table that stands has anything that moves.
    let mut tables: BTreeMap<&TableName, (Vec<&Change>, Vec<&Change>)> = BTreeMap::new();
    for change in read(changes()) {
        let moving = moved(change, dialect);
        if let Some(table) = moving.or_else(|| change.table())
            && asked.contains_key(table)
        {
            let (moves, rest) = tables.entry(table).or_default();
            if moving.is_some() { moves } else { rest }.push(change);
        }
    }
    tables
        .into_iter()
        .filter(|(_, (moves, _))| !moves.is_empty())
        .map(|(table, (moves, rest))| DiffError::RebuildBesideColumns {
            table: table.clone(),
            why: why_beside(&moves, &rest, dialect),
        })
        .collect()
}

/// What `moves` are, and why no rebuild is planned over them. No other plan is
/// promised: whether one runs depends on the rows, on what holds a column and on
/// what a rebuild is refused for, which that plan is asked when it is made
/// (DEC-2950.42).
fn why_beside(moves: &[&Change], rest: &[&Change], dialect: &(impl Dialect + ?Sized)) -> String {
    let mut said = Vec::new();
    for change in moves {
        if let Change::Column(ColumnChange::AddColumn { name, .. }) = change {
            said.push(format!("add the column `{}`", name.shown()));
        } else if let Change::Column(ColumnChange::DropColumn { column, .. }) = change {
            said.push(format!("drop the column `{}`", column.name.shown()));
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
    if moves
        .iter()
        .any(|change| dialect.needs_table_rebuild(change))
    {
        return format!(
            "the plan would {said}, and the table rebuild that would write that is not built yet \
             (#3544)"
        );
    }
    let mut needing: Vec<String> = Vec::new();
    for change in rest {
        let words = change_in_words(change);
        if dialect.needs_table_rebuild(change) && !needing.contains(&words) {
            needing.push(words);
        }
    }
    format!(
        "the plan would {said}, beside what needs the table rebuilt ({}), and a rebuild is planned \
         only where the table keeps its name and every column under its name; make the column or \
         name change and the other changes in separate plans; each plan is checked when it is \
         made, and may itself be refused (#3544)",
        needing.join(", ")
    )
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
    let rebuilt: BTreeMap<TableName, u64> = read(planned.iter())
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
    if !read(planned.iter()).any(|p| head(&p.change).is_some()) {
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
    let rebuilt: BTreeMap<&TableName, usize> = read(planned.iter())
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

/// Refuses a plan whose blocks stand against a dependency between two rebuilt
/// tables' keys: a foreign key added in a block that comes before the block that
/// makes the key it names, or one dropped in a block that comes after the block
/// that drops that key. The blocks go oldest table first (DEC-3291.3), and
/// `place` moves one only for a name. SQLite runs either order and ends in the
/// same file (measured), but the plan's own order check would find the step
/// reading a key that is not there, so it is refused by name here, and the two
/// changes are asked for in plans of their own (DEC-2950.43). Moving the blocks
/// by these dependencies as well is the next part of #2950.
pub(super) fn check_key_order(
    planned: &[PlannedChange],
    base: Side<'_>,
    dialect: &(impl Dialect + ?Sized),
    errs: &mut Vec<DiffError>,
) {
    let blocks: BTreeMap<&TableName, usize> = read(planned.iter())
        .enumerate()
        .filter_map(|(at, p)| head(&p.change).map(|(_, name)| (name, at)))
        .collect();
    if blocks.len() < 2 {
        return;
    }
    let heads = dialect.rebuild_heads(planned);
    let same = |a: &[ColumnName], b: &[ColumnName]| {
        a.len() == b.len() && a.iter().all(|column| b.iter().any(|other| other == column))
    };
    // Whether the block of `parent`, headed at `head`, makes (`made`) or drops
    // a key over `columns`.
    let holds = |parent: &TableName, head: usize, columns: &[ColumnName], made: bool| {
        planned.iter().enumerate().any(|(at, p)| {
            if heads[at] != Some(head) || p.change.table() != Some(parent) {
                return false;
            }
            let Change::Constraint(change) = &p.change else {
                return false;
            };
            match change {
                ConstraintChange::AddUnique { constraint, .. } => {
                    made && same(&constraint.columns, columns)
                }
                ConstraintChange::DropUnique { name, .. } => {
                    !made
                        && base
                            .schema
                            .tables
                            .get(parent)
                            .and_then(|table| table.unique.get(name))
                            .is_some_and(|unique| same(&unique.columns, columns))
                }
                ConstraintChange::SetPrimaryKey { from, to, .. } => {
                    let key = if made { to } else { from };
                    key.as_ref().is_some_and(|key| same(&key.columns, columns))
                }
                ConstraintChange::AddForeignKey { .. }
                | ConstraintChange::DropForeignKey { .. }
                | ConstraintChange::AddCheck { .. }
                | ConstraintChange::DropCheck { .. }
                | ConstraintChange::SetExclusion { .. } => false,
            }
        })
    };
    for (at, p) in planned.iter().enumerate() {
        let (Some(own), Some(child)) = (heads[at], p.change.table()) else {
            continue;
        };
        let Change::Constraint(change) = &p.change else {
            continue;
        };
        let (made, key) = match change {
            ConstraintChange::AddForeignKey {
                constraint: key, ..
            } => (true, (**key).clone()),
            ConstraintChange::DropForeignKey { name, .. } => {
                let Some(key) = base
                    .schema
                    .tables
                    .get(child)
                    .and_then(|table| table.foreign_keys.get(name))
                else {
                    continue;
                };
                (false, key.clone())
            }
            ConstraintChange::AddUnique { .. }
            | ConstraintChange::DropUnique { .. }
            | ConstraintChange::SetPrimaryKey { .. }
            | ConstraintChange::AddCheck { .. }
            | ConstraintChange::DropCheck { .. }
            | ConstraintChange::SetExclusion { .. } => continue,
        };
        let Some(&parent) = blocks.get(&key.references_table) else {
            continue;
        };
        // A key made must be there before the key that names it; a key dropped
        // must stay until the key that names it is gone.
        let wrong_way = if made { parent > own } else { parent < own };
        if wrong_way && holds(&key.references_table, parent, &key.references_columns, made) {
            let (child, parent_name) = (child.shown(), key.references_table.shown());
            let (what, before, after) = if made {
                ("makes", "before", "needs")
            } else {
                ("drops", "after", "still names")
            };
            errs.push(DiffError::RebuildOrder {
                why: format!(
                    "the rebuild of `{parent_name}` {what} the key that `{child}` {after}, and \
                     `{child}`'s rebuild would run {before} it; make the key change and the \
                     foreign key change in two plans (DEC-2950.43)"
                ),
            });
        }
    }
}

#[cfg(test)]
#[path = "rebuild_fold_tests.rs"]
mod tests;
