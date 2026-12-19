//! The table rebuild (item 8 of #2950, DEC-2950.24): the table is created under
//! another name, filled, dropped and renamed. The statements need a
//! transaction with foreign keys off, which apply and the rehearsal open from
//! the first statement's mark (DEC-2950.25).
//!
//! The changes a rebuild performs stay changes. They are its **parts**: the
//! foldable changes of its table that follow it with nothing between. A part
//! writes no statement, and its rebuild writes them all.

use std::collections::{BTreeMap, BTreeSet};

use pbps_dialect::{
    AddedByRebuild, Created, DialectError, NewKey, RebuildCheck, RebuildSequence, SchemaTest,
    WrittenTable,
};
use pbps_model::{
    Change, ColumnChange, ColumnName, ConstraintChange, DropGuard, IndexChange, IndexKey,
    ModuleChange, ModuleKind, PlannedChange, RowidColumns, Table, TableChange, TableName,
    ValueSource,
};

use super::{Sql, closed, column, index, local, need, qualified, statement, table};
use crate::catalog::text;
use crate::validate::{self, invalid};
use crate::{ident, layout, types};

/// The one list of what a rebuild performs. `None` for a change it cannot
/// perform; otherwise the change's table, and whether it fits `to`, the table
/// its rebuild writes, where it is done. With no table nothing is built and
/// nothing is asked: that is the question of membership. A rename is not one: it
/// keeps the column's values where the copy finds them by name, so it runs
/// before.
///
/// A rebuild writes none of what a flag asks for (partitions, a conversion, a
/// clustered or nonclustered layout, a parent's rehearsal), so a change with one
/// set fits no table, as the emitter would not write it on its own either. Each
/// foldable variant names every field, so that a new one is decided here.
fn performed<'a>(change: &'a Change, to: Option<&mut Table>) -> Option<(&'a TableName, bool)> {
    // What belongs to the rebuild and cannot be written by it.
    let unfit = to.is_none();
    let fits = match change {
        Change::Column(change) => match change {
            ColumnChange::AddColumn {
                uid: _,
                table: _,
                name,
                column,
            } => to.is_none_or(|t| t.columns.insert(name.clone(), (**column).clone()).is_none()),
            ColumnChange::DropColumn { uid: _, column } => {
                to.is_none_or(|t| t.columns.shift_remove(&column.name).is_some())
            }
            ColumnChange::AlterColumnType {
                uid: _,
                column,
                from,
                to: ty,
                from_nullable,
                to_nullable,
                from_collation,
                to_collation,
                through_external_partitions: false,
                using: None,
            } => to.is_none_or(|t| {
                t.columns.get_mut(&column.name).is_some_and(|found| {
                    let was = found.ty == *from
                        && found.nullable == *from_nullable
                        && found.collation == *from_collation;
                    found.ty = ty.clone();
                    found.nullable = *to_nullable;
                    found.collation = to_collation.clone();
                    was
                })
            }),
            // The copy takes each value as it stands, with no expression.
            ColumnChange::AlterColumnType { .. } => unfit,
            ColumnChange::AlterColumnNullability {
                uid: _,
                column,
                ty: _,
                to_nullable,
                collation: _,
                through_external_partitions: false,
            } => to.is_none_or(|t| {
                t.columns.get_mut(&column.name).is_some_and(|found| {
                    let was = found.nullable != *to_nullable;
                    found.nullable = *to_nullable;
                    was
                })
            }),
            ColumnChange::AlterColumnNullability { .. } => unfit,
            ColumnChange::AlterColumnDefault {
                uid: _,
                column,
                from,
                to: default,
            } => to.is_none_or(|t| {
                t.columns.get_mut(&column.name).is_some_and(|found| {
                    let was = match &found.value_source {
                        ValueSource::None => from.is_none(),
                        ValueSource::Default(text) => from.as_ref() == Some(text),
                        ValueSource::Identity(_)
                        | ValueSource::Sequence(_)
                        | ValueSource::Generated(_) => false,
                    };
                    found.value_source = default
                        .clone()
                        .map_or(ValueSource::None, ValueSource::Default);
                    was
                })
            }),
            ColumnChange::SetColumnDeprecated {
                uid: _,
                column,
                reason,
            } => to.is_none_or(|t| {
                t.columns
                    .get_mut(&column.name)
                    .map(|found| found.deprecated = reason.clone())
                    .is_some()
            }),
            ColumnChange::RenameColumn { .. }
            | ColumnChange::AlterColumnExpression { .. }
            | ColumnChange::AddComputedColumn { .. }
            | ColumnChange::DropComputedColumn { .. }
            | ColumnChange::AlterColumnNumbering { .. } => return None,
        },
        Change::Constraint(change) => match change {
            ConstraintChange::SetPrimaryKey {
                table: _,
                from,
                to: key,
                nonclustered: false,
            } => to.is_none_or(|t| {
                let was = t.primary_key == *from;
                t.primary_key.clone_from(key);
                was
            }),
            ConstraintChange::SetPrimaryKey { .. } => unfit,
            ConstraintChange::AddUnique {
                table: _,
                name,
                constraint,
                clustered: false,
            } => to.is_none_or(|t| t.unique.insert(name.clone(), constraint.clone()).is_none()),
            ConstraintChange::AddUnique { .. } => unfit,
            ConstraintChange::DropUnique { table: _, name } => {
                to.is_none_or(|t| t.unique.remove(name).is_some())
            }
            ConstraintChange::AddForeignKey {
                table: _,
                name,
                constraint,
            } => to.is_none_or(|t| {
                let key = (**constraint).clone();
                t.foreign_keys.insert(name.clone(), key).is_none()
            }),
            ConstraintChange::DropForeignKey { table: _, name } => {
                to.is_none_or(|t| t.foreign_keys.remove(name).is_some())
            }
            ConstraintChange::AddCheck {
                table: _,
                name,
                constraint,
            } => to.is_none_or(|t| t.checks.insert(name.clone(), constraint.clone()).is_none()),
            ConstraintChange::DropCheck { table: _, name } => {
                to.is_none_or(|t| t.checks.remove(name).is_some())
            }
            ConstraintChange::SetExclusion { .. } => return None,
        },
        Change::Index(change) => match change {
            IndexChange::AddIndex {
                table: _,
                name,
                index,
                clustered: false,
                rehearsal: None,
            } => to.is_none_or(|t| t.indexes.insert(name.clone(), (**index).clone()).is_none()),
            IndexChange::AddIndex { .. } => unfit,
            IndexChange::DropIndex { table: _, name } => {
                to.is_none_or(|t| t.indexes.remove(name).is_some())
            }
            IndexChange::BuildPartitionedIndex(_)
            | IndexChange::SetIndexStorageParameters { .. } => return None,
        },
        Change::Table(_)
        | Change::TableProperty(_)
        | Change::Partition(_)
        | Change::Policy(_)
        | Change::Row(_)
        | Change::Module(_)
        | Change::Permission(_)
        | Change::TypeValue(_)
        | Change::Role(_)
        | Change::Type(_)
        | Change::Extension(_)
        | Change::Search(_) => return None,
    };
    Some((change.table()?, fits))
}

/// The table of a change a rebuild can perform.
fn foldable(change: &Change) -> Option<&TableName> {
    performed(change, None).map(|(table, _)| table)
}

/// Whether a rebuild of its table performs `change`.
pub(crate) fn performs(change: &Change) -> bool {
    foldable(change).is_some()
}

/// The table a change rebuilds, if it is a rebuild.
fn rebuilt(change: &Change) -> Option<&TableName> {
    if let Change::Table(TableChange::RebuildTable { name, .. }) = change {
        Some(name)
    } else {
        None
    }
}

/// Whether a change's table is `table` to SQLite, which compares identifiers
/// with ASCII case ignored. Under another spelling it is still that table: such
/// a change is a part of its rebuild where it follows it, and may not stand
/// apart from it.
fn is_of(found: Option<&TableName>, table: &TableName) -> bool {
    found.is_some_and(|found| {
        ident::same(&found.schema, &table.schema) && ident::same(&found.name, &table.name)
    })
}

#[cfg(test)]
thread_local! {
    /// How often this thread walked back for one change's rebuild.
    pub(crate) static HEAD_WALKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// How often it checked every rebuild of a plan.
    pub(crate) static WHOLE_PLAN_CHECKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// How often it decided the plan's one schema-test target.
    pub(crate) static PLAN_TESTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// How many changes the looks back for an earlier rebuild read.
    pub(crate) static READ_BACK: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The position of the rebuild the change at `position` is a part of.
///
/// The walk back is bounded by the run of foldable changes on one table: it
/// stops at the first change that is not one of them.
pub(crate) fn head_of(changes: &[PlannedChange], position: usize) -> Option<usize> {
    #[cfg(test)]
    HEAD_WALKS.with(|count| count.set(count.get() + 1));
    let table = foldable(&changes[position].change)?;
    for (at, before) in changes[..position].iter().enumerate().rev() {
        if let Some(name) = rebuilt(&before.change) {
            return is_of(Some(name), table).then_some(at);
        }
        if !is_of(foldable(&before.change), table) {
            return None;
        }
    }
    None
}

/// [`head_of`] for every change of a plan, in one pass over it.
pub(crate) fn heads(changes: &[PlannedChange]) -> Vec<Option<usize>> {
    let mut current: Option<(usize, &TableName)> = None;
    changes
        .iter()
        .enumerate()
        .map(|(at, planned)| {
            if let Some(name) = rebuilt(&planned.change) {
                current = Some((at, name));
                return None;
            }
            let part = foldable(&planned.change);
            current = current.filter(|(_, name)| is_of(part, name));
            current.map(|(head, _)| head)
        })
        .collect()
}

/// [`heads`] for a loop that only asks which changes are parts. A plan with no
/// rebuild has none, and gets no list as long as itself to say so.
pub(crate) fn part_heads(changes: &[PlannedChange]) -> Vec<Option<usize>> {
    if changes
        .iter()
        .any(|planned| rebuilt(&planned.change).is_some())
    {
        heads(changes)
    } else {
        Vec::new()
    }
}

/// Refuses a plan that rebuilds a table twice, or holds a change of a rebuilt
/// table apart from its rebuild: written on its own, it would act on the table
/// before the copy or after, which is not the plan that was reviewed.
fn each_rebuild_stands_whole(changes: &[PlannedChange]) -> Result<(), DialectError> {
    #[cfg(test)]
    WHOLE_PLAN_CHECKS.with(|count| count.set(count.get() + 1));
    // A table's two names as SQLite compares them, to its rebuild.
    let folded = |t: &TableName| (t.schema.to_ascii_lowercase(), t.name.to_ascii_lowercase());
    let mut rebuilds = BTreeMap::new();
    for (at, planned) in changes.iter().enumerate() {
        // A rebuild runs on a connection held so that no statement changes a
        // setting of it, which the edit of a stored text must. The differ plans
        // no edit beside a rebuild (#3485).
        if matches!(
            planned.change,
            Change::Table(TableChange::EditStoredTypes { .. })
        ) {
            return Err(invalid(
                "a plan that rebuilds a table holds no edit of a table's stored types".to_owned(),
            ));
        }
        if let Some(name) = rebuilt(&planned.change)
            && rebuilds.insert(folded(name), (at, name)).is_some()
        {
            let shown = name.shown();
            return Err(invalid(format!("`{shown}` is rebuilt twice in one plan")));
        }
    }
    for (planned, head) in changes.iter().zip(heads(changes)) {
        let own = foldable(&planned.change).and_then(|t| rebuilds.get(&folded(t)));
        if let Some(&(at, name)) = own
            && head != Some(at)
        {
            return Err(invalid(format!(
                "a change of `{}` stands apart from the rebuild of that table; the changes a \
                 rebuild performs follow it with nothing between",
                name.shown()
            )));
        }
    }
    Ok(())
}

/// What SQLite allows a table, or a list of result columns, by default
/// (`SQLITE_MAX_COLUMN`).
const COLUMN_LIMIT: usize = 2000;

/// Whether no rebuild is ahead of the one at `head`. Read backwards: a later
/// rebuild meets the one before it within that one's changes, so asking it of
/// every head reads the plan once, whatever stands ahead of the first.
fn first_rebuild(changes: &[PlannedChange], head: usize) -> bool {
    !changes[..head].iter().rev().any(|planned| {
        #[cfg(test)]
        READ_BACK.with(|count| count.set(count.get() + 1));
        rebuilt(&planned.change).is_some()
    })
}

/// Where SQLite's schema test is asked in a plan: one table, and one column of it
/// in each shape the test meets it in. The test reads the whole schema whatever
/// table it names, so the plan decides it once, from its first rebuild that writes
/// triggers again, and not for each rebuild (DEC-2950.44).
struct PlanTest {
    /// The table and a column it holds before its rebuild: asked before the plan's
    /// first statement, whichever table that rebuilds.
    stored: SchemaTest,
    /// The column it holds after: asked after the plan's last rebuild, when the
    /// table is rebuilt and no later rebuild touches it (a table is rebuilt at most
    /// once in a plan, `each_rebuild_stands_whole`).
    rebuilt: String,
}

/// The plan's one [`PlanTest`], or `None` where no rebuild writes a trigger again.
/// A table with no column to ask through has been refused when the plan was made,
/// so reaching one here is a plan that was not made by `plan`.
fn plan_test(changes: &[PlannedChange]) -> Result<Option<PlanTest>, DialectError> {
    #[cfg(test)]
    PLAN_TESTS.with(|count| count.set(count.get() + 1));
    let Some((name, before, after)) = changes.iter().find_map(|planned| {
        let Change::Table(TableChange::RebuildTable {
            name,
            before,
            after,
            restated,
            ..
        }) = &planned.change
        else {
            return None;
        };
        (!restated.is_empty()).then_some((name, before, after))
    }) else {
        return Ok(None);
    };
    fn pick(table: &Table) -> Option<&str> {
        crate::rebuild::schema_test_column(table.columns.keys().map(ColumnName::raw))
    }
    let (Some(stored), Some(rebuilt)) = (pick(before), pick(after)) else {
        return Err(invalid(format!(
            "the rebuild of `{}`: {}; the plan was not made by `plan`",
            name.shown(),
            crate::rebuild::NO_TEST_COLUMN
        )));
    };
    Ok(Some(PlanTest {
        stored: SchemaTest {
            table: name.clone(),
            column: stored.to_owned(),
        },
        rebuilt: rebuilt.to_owned(),
    }))
}

/// The parts of the rebuild of `table` at `head`.
fn parts<'a>(
    changes: &'a [PlannedChange],
    head: usize,
    table: &'a TableName,
) -> impl Iterator<Item = &'a PlannedChange> {
    changes[head + 1..]
        .iter()
        .take_while(move |planned| is_of(foldable(&planned.change), table))
}

/// The one row requirement of a rebuild: those of its parts, checked before its
/// first statement. The parts run no statement of their own to carry them.
pub(crate) fn guard(
    changes: &[PlannedChange],
    head: usize,
) -> Result<Option<DropGuard>, DialectError> {
    let Change::Table(TableChange::RebuildTable { uid, name, .. }) = &changes[head].change else {
        return Err(invalid("this change is not a table rebuild".to_owned()));
    };
    let mut merged: Option<DropGuard> = None;
    let own = std::iter::once(&changes[head]).chain(parts(changes, head, name));
    for guard in own.filter_map(|planned| planned.drop_guard.as_ref()) {
        if guard.table_uid != *uid
            || !is_of(Some(&guard.table), name)
            || guard.detach_from.is_some()
        {
            return Err(invalid(format!(
                "a row requirement among the changes of the rebuild of `{}` names another table",
                name.shown()
            )));
        }
        match &mut merged {
            None => merged = Some(guard.clone()),
            Some(merged) => merged.requirements.extend(guard.requirements.clone()),
        }
    }
    Ok(merged)
}

/// The statements of the rebuild at `head`.
pub(crate) fn emit(changes: &[PlannedChange], head: usize) -> Sql {
    let Change::Table(TableChange::RebuildTable {
        uid,
        name,
        before,
        after,
        layout: stored,
        statistics,
        max_rows,
        rowid,
        restated,
    }) = &changes[head].change
    else {
        return Err(invalid("this change is not a table rebuild".to_owned()));
    };
    let shown = name.shown();
    stored
        .fits(before)
        .map_err(|why| invalid(format!("the rebuild of `{shown}`: {why}")))?;
    // Asked at the plan's first rebuild, of all of them: every pass over a plan
    // emits that one, and no later one reads the whole plan again.
    let first = first_rebuild(changes, head);
    if first {
        each_rebuild_stands_whole(changes)?;
    }
    // The plan's one target: decided where the plan is first met, and again only
    // at its last rebuild, which writes the statements that ask it.
    let last = !changes[head + 1..]
        .iter()
        .any(|planned| rebuilt(&planned.change).is_some());
    let test = if first || last {
        plan_test(changes)?
    } else {
        None
    };
    let made = replayed(before, parts(changes, head, name))
        .map_err(|why| invalid(format!("the rebuild of `{shown}`: {why}")))?;
    if compared(&made) != compared(after) {
        return Err(invalid(format!(
            "the rebuild of `{shown}`: the changes that follow it do not make the whole difference \
             between the table as it stands and as it is declared"
        )));
    }

    // Sets: each column of a wide table asks them. What `ADD COLUMN` takes is
    // added by it, to the table that stands, and copied with the rest: a row's
    // default is the engine's own reading there, which is not what an insert
    // that leaves the column out writes (`DEFAULT 1.00` of a text column gives
    // `1.00` and `1.0`, DEC-3544.1).
    let mut added: BTreeSet<&ColumnName> = BTreeSet::new();
    let mut in_place: BTreeSet<&ColumnName> = BTreeSet::new();
    // What the copy does with each added column the rebuild itself writes: the
    // one answer the differ and the plan's note read too (DEC-3544.8).
    let mut written_as: BTreeMap<&ColumnName, AddedByRebuild> = BTreeMap::new();
    // `DROP COLUMN` takes the columns it can, from the table that stands, and
    // the rebuild does not write them. Where the table holds such a column in
    // a key, a check or an index the rebuild itself takes away, the engine
    // refuses the drop while that stands: it is made after the rebuild, which
    // writes the column once more where it stood, as the plan that releases
    // the column would (DEC-3544.2).
    let (mut early, mut late): (Vec<&ColumnName>, Vec<&ColumnName>) = (Vec::new(), Vec::new());
    let mut in_place_drops: Vec<&ColumnName> = Vec::new();
    for planned in parts(changes, head, name) {
        if let Change::Column(ColumnChange::AddColumn { name, .. }) = &planned.change {
            added.insert(name);
            if need::reason(&planned.change).is_none() {
                in_place.insert(name);
            }
            if let Some(how) = need::written_by_the_rebuild(&planned.change, Some(after)) {
                written_as.insert(name, how);
            }
        }
        if let Change::Column(ColumnChange::DropColumn { column, .. }) = &planned.change
            && need::reason(&planned.change).is_none()
        {
            in_place_drops.push(&column.name);
        }
    }
    // A column dropped and added again is replaced, and its drop waits for the
    // rebuild only where a fact holds it: an approximate reading of a check's
    // text must not refuse what the engine runs (`length(b)` beside a column
    // `length`), so a text-held one is dropped early and the engine judges it
    // at the rehearsal, as it judges the first of two plans (DEC-3544.3).
    for column in in_place_drops {
        if held(before, column, listed(added.iter().copied(), column)) {
            late.push(column);
        } else {
            early.push(column);
        }
    }
    // One name dropped and added is a replaced column: the plans that make it
    // are the drop, then the add, and one plan runs the same two statements
    // ahead of the rebuild (DEC-3544.3). Two shapes have no such order here, and
    // the order of the engine's statements is `order_of_drops_and_adds`'s. Names are compared as the engine
    // does: `c` replaced by `C` is this row.
    let dropped: Vec<&ColumnName> = parts(changes, head, name)
        .filter_map(|planned| {
            if let Change::Column(ColumnChange::DropColumn { column, .. }) = &planned.change {
                Some(&column.name)
            } else {
                None
            }
        })
        .collect();
    for column in added
        .iter()
        .copied()
        .filter(|c| listed(dropped.iter().copied(), c))
    {
        let why = if !in_place.contains(column) {
            "the rebuild itself would write the new column, and the table it writes would hold the name twice"
        } else if listed(late.iter().copied(), column) {
            "the drop waits for the rebuild, which takes away what holds the column, and the add cannot run \
             while the old column stands"
        } else {
            continue;
        };
        return Err(invalid(format!(
            "the rebuild of `{shown}`: the column `{}` is dropped and added in one plan, and {why} (#3544) (DEC-3544.3)",
            column.shown()
        )));
    }
    // The engine's `DROP COLUMN` refuses the last column, and a plan that
    // replaces every column has no route today (#3544).
    if (!early.is_empty() || !late.is_empty())
        && in_place.is_empty()
        && before
            .columns
            .keys()
            .all(|column| listed(early.iter().chain(&late).copied(), column))
    {
        return Err(invalid(format!(
            "the rebuild of `{shown}`: it drops every column the table has and adds none that `ADD COLUMN` takes, and SQLite refuses to drop the last column (#3544)"
        )));
    }
    // The risk gate reads the plan's statement, so it is held to the tables.
    if *rowid != RowidColumns::between(alias(before), alias(after)) {
        return Err(invalid(format!(
            "the rebuild of `{shown}`: the plan does not say which column is the rowid as the two \
             tables make it"
        )));
    }
    // The columns that stay keep the database's order, and new ones follow in
    // the declaration's (DEC-2950.28).
    let kept: Vec<&ColumnName> = before
        .columns
        .keys()
        .filter(|column| {
            (after.columns.contains_key(*column) && !added.contains(column))
                || listed(late.iter().copied(), column)
        })
        .collect();
    let mut written = (**after).clone();
    written.columns = kept
        .iter()
        .copied()
        .chain(after.columns.keys().filter(|column| !kept.contains(column)))
        .map(|column| {
            let found = after
                .columns
                .get(column)
                .unwrap_or_else(|| &before.columns[column]);
            (column.clone(), found.clone())
        })
        .collect();

    // The name is validated as declared: validation keeps the intermediate
    // one's prefix from every table.
    if let Some(error) = validate::table(name, &written).into_iter().next() {
        return Err(error);
    }
    // Created under another name, where an expression that qualifies a column by
    // the table's own is "no such column". An index is created after the rename.
    if let Some((check, _)) = written
        .checks
        .iter()
        .find(|(_, check)| text::qualifies(&check.expression, &name.name))
    {
        return Err(invalid(format!(
            "the rebuild of `{shown}`: check `{}` names its table, which the rebuild creates under \
             another name; write its columns bare",
            check.shown()
        )));
    }
    let from = qualified(name)?;
    let between = table::intermediate(uid, &name.schema);
    let to = qualified(&between)?;

    let new_key = alias(after)
        .filter(|column| alias(before) != Some(*column) || added.contains(column))
        // A default that fills the column is every row's key: a second row or a
        // value that is no integer fails the copy, and none of them is NULL.
        .filter(|column| !(in_place.contains(column) && need::fills(&after.columns[*column])))
        .map(|column| {
            if added.contains(&column) {
                NewKey::Unfilled(column.clone())
            } else {
                NewKey::From(column.clone())
            }
        });
    // The database holds no row where the new key is a column nothing fills.
    let unfilled = matches!(new_key, Some(NewKey::Unfilled(_)));
    // The parts the plan leaves alone keep the database's order too
    // (DEC-3291.2).
    let order = layout::arranged(stored, before, &written);
    let mut create = table::body(&between, &written, &order)?;
    create.creates.push(Created::Table(between.clone()));
    // A column the rebuild writes for its default, which the engine cannot add:
    // a nullable one keeps NULL in the rows that exist (the copy names it and
    // gives NULL), a `NOT NULL` one is left out and its default fills each row
    // (DEC-3544.6). Chosen by the text of the default, which only approximates
    // the engine's own test and its reading of the value, so the precheck asks
    // the engine for each of them, of either kind, before any row is written
    // (DEC-3544.7).
    let for_default: Vec<(ColumnName, String)> = written
        .columns
        .iter()
        .filter(|(column, _)| {
            matches!(
                written_as.get(column),
                Some(AddedByRebuild::Null | AddedByRebuild::Default)
            )
        })
        .filter_map(|(column, def)| {
            let ValueSource::Default(text) = &def.value_source else {
                return None;
            };
            Some((column.clone(), super::closed(text)))
        })
        .collect();
    let nulled: Vec<String> = written
        .columns
        .keys()
        .filter(|column| written_as.get(column) == Some(&AddedByRebuild::Null))
        .map(|column| local(column.raw()))
        .collect::<Result<_, _>>()?;
    let check = RebuildCheck {
        table: name.clone(),
        written_for_default: for_default,
        restated: restated.clone(),
        schema_test: test
            .as_ref()
            .filter(|_| first)
            .map(|test| test.stored.clone()),
        columns: before.columns.keys().cloned().collect(),
        layout: (**stored).clone(),
        statistics: *statistics,
        max_rows: *max_rows,
        key_changes: key_columns(before) != key_columns(after),
        sequence: first.then(|| sequence(changes)),
        new_key,
    };

    // Where the new table has a key that *is* the rowid, the key's column
    // carries it, and naming both would be two values for one. A column that was
    // not that key before gives each row its value as the rowid, which is what
    // the declaration asks (`NewKey::From`). With no such key the rows keep
    // their rowids, listed by whichever of its names is free (DEC-2950.28).
    let mut columns = Vec::new();
    if alias(after).is_none() {
        let free = ["rowid", "_rowid_", "oid"].into_iter().find(|candidate| {
            before
                .columns
                .keys()
                .chain(after.columns.keys())
                .all(|column| !ident::same(column.raw(), candidate))
        });
        let Some(free) = free else {
            return Err(invalid(format!(
                "the rebuild of `{shown}`: columns take every name of the rowid, so the rows could \
                 not keep theirs"
            )));
        };
        // Bare: the three are names SQLite gives the rowid, not columns.
        columns.push(free.to_owned());
    }
    // In the order the new table has them, as two plans would leave them.
    let filled: Vec<&ColumnName> = written
        .columns
        .keys()
        .filter(|column| in_place.contains(column))
        .collect();
    let standing: Vec<&ColumnName> = before.columns.keys().collect();
    let Some((steps, at_most)) = order_of_drops_and_adds(&standing, &early, &filled) else {
        return Err(invalid(format!(
            "the rebuild of `{shown}`: it drops every column the table has, and the only column \
             it adds that `ADD COLUMN` takes is under the name of the one dropped last; SQLite \
             refuses to drop the last column of a table and to add a name that stands (#3544) \
             (DEC-3544.3)"
        )));
    };
    let mut out = Vec::new();
    for step in steps {
        out.extend(match step {
            Step::Drop(column) => column::drop_column(name, column)?,
            Step::Add(column) => column::add(name, column, &written.columns[column])?,
        });
    }
    for column in kept.iter().copied().chain(filled.iter().copied()) {
        columns.push(local(column.raw())?);
    }
    // The engine refuses a table, and a list of result columns, of more than
    // `SQLITE_MAX_COLUMN` (2,000 unless the library is built otherwise, as the
    // bundled one is not). A column held by what the rebuild takes away stays in
    // the written table until the rebuild is done, and the copy lists the rowid
    // too, so one plan can need more room than the two plans it replaces. It is
    // said here by name, with the count, before any statement is run, and not
    // left to the engine's words at the rehearsal (#3544).
    // The `NULL`s the copy gives are listed too, in its insert list and its select
    // list (measured: 2,001 expressions are refused).
    let (written_width, copy_width) = (written.columns.len(), columns.len() + nulled.len());
    let over = [
        (
            at_most,
            "the table would hold {n} columns while the adds run",
        ),
        (written_width, "the table it writes would hold {n} columns"),
        (
            copy_width,
            "its copy would list {n} columns, the rowid included",
        ),
    ]
    .into_iter()
    .find(|(width, _)| *width > COLUMN_LIMIT);
    if let Some((width, what)) = over {
        // Facts only: whether another sequence of plans fits depends on keys and
        // rowids this does not simulate.
        return Err(invalid(format!(
            "the rebuild of `{shown}`: {}, and SQLite allows {COLUMN_LIMIT} (#3544)",
            what.replace("{n}", &width.to_string())
        )));
    }
    // Nothing to list: no column stays and an added column is the rowid. The
    // table then holds no row, so there is no copy to write.
    if columns.is_empty() && !unfilled {
        return Err(invalid(format!(
            "the rebuild of `{shown}`: no column of the table stays, so there is nothing to copy \
             its rows by"
        )));
    }
    let copy = (!columns.is_empty()).then(|| {
        let values = [columns.clone(), vec!["NULL".to_owned(); nulled.len()]].concat();
        let (columns, values) = (
            [columns.clone(), nulled].concat().join(", "),
            values.join(", "),
        );
        statement(
            [
                "INSERT INTO ",
                &to,
                " (",
                &columns,
                ") SELECT ",
                &values,
                " FROM ",
                &from,
            ]
            .concat(),
        )
    });

    out.push(create);
    out.extend(copy);
    out.extend([
        statement(["DROP TABLE ", &from].concat()),
        // Without it the rename reads every view and trigger of the schema
        // again while one of them names the table that is gone.
        statement("PRAGMA legacy_alter_table = ON".to_owned()),
        statement(["ALTER TABLE ", &to, " RENAME TO ", &local(&name.name)?].concat())
            .renaming(between, name.clone()),
        statement("PRAGMA legacy_alter_table = OFF".to_owned()),
    ]);
    for index_name in &order.indexes {
        out.push(index::create(
            name,
            index_name,
            &written.indexes[index_name],
        )?);
    }
    // The triggers are written again from the text the database stores, in the
    // order it holds them (DEC-2950.44).
    for object in restated {
        out.push(statement(closed(&object.text)));
    }
    for column in &late {
        out.extend(column::drop_column(name, column)?);
    }
    // `DROP TABLE` took the table's statistics. Inside the transaction, so a
    // later failure takes these back with the rest (DEC-3291.4). Qualified:
    // `ANALYZE "main"` alone is the whole database.
    if *statistics {
        out.push(statement(["ANALYZE ", &from].concat()));
    }
    // SQLite's own schema test, once for the plan, after its last rebuild: with
    // `legacy_alter_table` off a rename of a column to itself reads every view
    // and trigger of the schema again and refuses the first that fails, naming
    // it. Run in a savepoint that is rolled back, which leaves the schema as it
    // was (DEC-2950.44).
    if let Some(test) = test.filter(|_| last) {
        let (table, column) = (qualified(&test.stored.table)?, local(&test.rebuilt)?);
        out.extend([
            statement("SAVEPOINT pbps_schema_test".to_owned()),
            statement(
                [
                    "ALTER TABLE ",
                    &table,
                    " RENAME COLUMN ",
                    &column,
                    " TO ",
                    &column,
                ]
                .concat(),
            ),
            statement("ROLLBACK TO pbps_schema_test".to_owned()),
            statement("RELEASE pbps_schema_test".to_owned()),
        ]);
    }
    // Asked before the rebuild's first statement, whichever that is.
    out[0].rebuild = Some(check);
    Ok(out)
}

/// Whether `table` holds `column` in a key, a foreign key, a check or an index:
/// what the rebuild takes away with the column, and what the engine's own
/// `DROP COLUMN` refuses while it stands. A check or a predicate is read as
/// text, by the scanner the order uses, which may hold more than reads (it only
/// moves the drop behind the rebuild, where it is as right) and holds a name in
/// any of the engine's spellings of it. `facts_only` leaves the text out: the
/// names a key, a unique constraint, a foreign key or an index lists are
/// facts, a refusal by name may rest on them, and the text may only choose a
/// route.
fn held(table: &Table, column: &ColumnName, facts_only: bool) -> bool {
    let names = |list: &[ColumnName]| list.iter().any(|c| ident::same(c.raw(), column.raw()));
    // The one reading of "this text reads that column", the order's own.
    let spelled = |text: &str| !facts_only && crate::ordering::may_read_column(text, column.raw());
    table
        .primary_key
        .as_ref()
        .is_some_and(|k| names(&k.columns))
        || table.unique.values().any(|u| names(&u.columns))
        || table.foreign_keys.values().any(|k| names(&k.columns))
        || table.checks.values().any(|c| spelled(&c.expression))
        || table.indexes.values().any(|i| {
            names(&i.include)
                || i.filter.as_deref().is_some_and(spelled)
                || i.columns.iter().any(|k| match &k.key {
                    IndexKey::Column(c) => ident::same(c.raw(), column.raw()),
                    IndexKey::Expression(text) => spelled(text),
                })
        })
}

/// One statement the engine runs ahead of a rebuild.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Step<'a> {
    Drop(&'a ColumnName),
    Add(&'a ColumnName),
}

/// The order of the engine's `DROP COLUMN` and `ADD COLUMN` ahead of a rebuild,
/// and the most columns the table holds on the way; or none, where no order
/// runs. `standing` is the table's columns, `early` the ones dropped here (a
/// column held by what the rebuild takes away is dropped after it and stands
/// throughout) and `adds` the columns added in place (DEC-3544.3).
///
/// SQLite constrains the order three ways only: it will not drop a table's last
/// column, it will not add a name that stands, and it holds a table to a column
/// limit. So every early drop goes first, so that the limit has the most room,
/// and a column that is added again under its name is gone before it is added,
/// except where every standing column is an early drop: one KEEPER then stays
/// until another stands. It is a column the plan does not add again if there is
/// one, else the last. It leaves right after the first add that is not under its
/// own name, and the rest of the adds follow in the order given, its own name
/// among them. No order exists only where the plan adds no column but the
/// keeper's own name, or none. The peak is the running maximum of the sequence,
/// and is the least that any valid order reaches (proven against the engine by
/// exhaustion, in the tests).
pub(crate) fn order_of_drops_and_adds<'a>(
    standing: &[&'a ColumnName],
    early: &[&'a ColumnName],
    adds: &[&'a ColumnName],
) -> Option<(Vec<Step<'a>>, usize)> {
    let every = standing
        .iter()
        .all(|column| listed(early.iter().copied(), column));
    let keeper = every
        .then(|| {
            let chosen = standing
                .iter()
                .rev()
                .find(|column| !listed(adds.iter().copied(), column))
                .or(standing.last())?;
            early
                .iter()
                .copied()
                .find(|found| ident::same(found.raw(), chosen.raw()))
        })
        .flatten();
    let is_keeper =
        |column: &ColumnName| keeper.is_some_and(|k| ident::same(k.raw(), column.raw()));
    let mut steps: Vec<Step<'a>> = early
        .iter()
        .copied()
        .filter(|column| !is_keeper(column))
        .map(Step::Drop)
        .collect();
    match keeper {
        None => steps.extend(adds.iter().copied().map(Step::Add)),
        Some(keeper) => {
            // The keeper leaves as soon as another column stands: after the
            // first add that is not under its own name, so that the table is
            // never wider than that one add makes it. The rest follow in the
            // order given, its own name among them.
            let first = adds.iter().position(|column| !is_keeper(column))?;
            steps.push(Step::Add(adds[first]));
            steps.push(Step::Drop(keeper));
            steps.extend(
                adds.iter()
                    .enumerate()
                    .filter(|(at, _)| *at != first)
                    .map(|(_, column)| Step::Add(column)),
            );
        }
    }
    let (mut width, mut most) = (standing.len(), standing.len());
    for step in &steps {
        match step {
            Step::Drop(_) => width -= 1,
            Step::Add(_) => width += 1,
        }
        most = most.max(width);
    }
    Some((steps, most))
}

/// Whether `column` is one of `list`, as SQLite compares names: with ASCII case
/// ignored.
fn listed<'a>(mut list: impl Iterator<Item = &'a ColumnName>, column: &ColumnName) -> bool {
    list.any(|found| ident::same(found.raw(), column.raw()))
}

/// What the plan does to the order of the tables and to the keys between them,
/// for the first of its rebuilds to ask about.
pub(crate) fn sequence(changes: &[PlannedChange]) -> RebuildSequence {
    let mut found = RebuildSequence {
        rebuilds: Vec::new(),
        creates: Vec::new(),
        drops: Vec::new(),
        trigger_drops: Vec::new(),
        trigger_tables: Vec::new(),
    };
    // A drop whose name a rename takes runs before that rename (DEC-536.1), so
    // before any rebuild: listed, it would be the table that took the name.
    let taken = |name: &TableName| {
        changes.iter().any(|planned| {
            matches!(&planned.change, Change::Table(TableChange::RenameTable { to, .. })
                if ident::same(&to.name, &name.name))
        })
    };
    for planned in changes {
        if let Change::Table(TableChange::RebuildTable { name, after, .. }) = &planned.change {
            found.rebuilds.push(WrittenTable {
                table: name.clone(),
                foreign_keys: after.foreign_keys.clone().into_iter().collect(),
            });
        }
        if let Change::Table(TableChange::DropTable { name, .. }) = &planned.change
            && !taken(name)
        {
            found.drops.push(name.clone());
        }
        if let Change::Module(ModuleChange::DropModule { id, kind }) = &planned.change
            && *kind == ModuleKind::Trigger
        {
            found.trigger_drops.push(id.object_name().name);
        }
        if let Change::Module(
            ModuleChange::CreateModule { id, module }
            | ModuleChange::AlterModule { id, module, .. },
        ) = &planned.change
            && module.kind == ModuleKind::Trigger
            && let Some(on) = id.attached_to()
        {
            let on = TableName::new(on.schema.clone(), on.name.clone());
            found.trigger_tables.push(on);
        }
        // With the keys the differ plans as additions, which `emit_at` writes
        // inside the `CREATE`.
        if let Change::Table(TableChange::CreateTable { name, table, .. }) = &planned.change {
            let declared = table.foreign_keys.clone().into_iter();
            found.creates.push(WrittenTable {
                table: name.clone(),
                foreign_keys: declared.chain(super::added(changes, name)).collect(),
            });
        }
    }
    found
}

/// The column that is the table's rowid, if its key is.
pub(crate) fn alias(table: &Table) -> Option<&ColumnName> {
    let [only] = &table.primary_key.as_ref()?.columns[..] else {
        return None;
    };
    table
        .columns
        .get(only)
        .is_some_and(|column| types::rowid_alias(&column.ty))
        .then_some(only)
}

pub(crate) fn key_columns(table: &Table) -> Option<&[ColumnName]> {
    table.primary_key.as_ref().map(|key| &key.columns[..])
}

/// `table` as the replay compares it: without what a rebuild does not write,
/// and every type in this engine's one spelling. The head's tables carry that
/// spelling, while an added column carries the declared one.
fn compared(table: &Table) -> Table {
    let mut table = table.clone();
    table.description = None;
    for column in table.columns.values_mut() {
        column.description = None;
        if let Ok(normal) = types::normalize(&column.ty) {
            column.ty = normal;
        }
    }
    table
}

/// `before` with each part applied. A part that takes away what is not there,
/// or adds what is, is refused: the plan and the table it was made from
/// disagree.
fn replayed<'a>(
    before: &Table,
    parts: impl Iterator<Item = &'a PlannedChange>,
) -> Result<Table, String> {
    let mut table = before.clone();
    for planned in parts {
        if !performed(&planned.change, Some(&mut table)).is_some_and(|(_, fits)| fits) {
            return Err(format!(
                "a change that follows it does not fit the table it was made from, or asks for \
                 what a rebuild does not write: {}",
                planned.change.subject()
            ));
        }
    }
    Ok(table)
}
