//! The table rebuild (item 8 of #2950, DEC-2950.24): the table is created under
//! another name, filled, dropped and renamed. The statements need a
//! transaction with foreign keys off; no executor opens one yet, so each
//! refuses them.
//!
//! The changes a rebuild performs stay changes. They are its **parts**: the
//! foldable changes of its table that follow it with nothing between. A part
//! writes no statement, and its rebuild writes them all.

use pbps_dialect::{Created, DialectError, NewKey, RebuildCheck};
use pbps_model::{
    Change, ColumnChange, ColumnName, ConstraintChange, DropGuard, IndexChange, PlannedChange,
    Table, TableChange, TableName, ValueSource,
};

use super::{Sql, index, local, qualified, statement, table};
use crate::validate::{self, invalid};
use crate::{ident, types};

/// What a part does to the table its rebuild writes; `false` where it does not
/// fit the table it finds.
type Performs<'a> = Box<dyn FnOnce(&mut Table) -> bool + 'a>;

/// The one list of what a rebuild performs: the table of such a change and what
/// it does there, or `None` for a change a rebuild cannot perform. A rename is
/// not one: it keeps the column's values where the copy finds them by name, so
/// it runs before.
fn performed(change: &Change) -> Option<(&TableName, Performs<'_>)> {
    // What belongs to the rebuild and cannot be written by it.
    let unfit = || -> Performs<'_> { Box::new(|_: &mut Table| false) };
    let performs: Performs<'_> = match change {
        Change::Column(change) => match change {
            ColumnChange::AddColumn { name, column, .. } => Box::new(move |t: &mut Table| {
                t.columns.insert(name.clone(), (**column).clone()).is_none()
            }),
            ColumnChange::DropColumn { column, .. } => {
                Box::new(move |t: &mut Table| t.columns.shift_remove(&column.name).is_some())
            }
            ColumnChange::AlterColumnType {
                column,
                from,
                to,
                from_nullable,
                to_nullable,
                from_collation,
                to_collation,
                using: None,
                ..
            } => Box::new(move |t: &mut Table| {
                t.columns.get_mut(&column.name).is_some_and(|found| {
                    let was = found.ty == *from
                        && found.nullable == *from_nullable
                        && found.collation == *from_collation;
                    found.ty = to.clone();
                    found.nullable = *to_nullable;
                    found.collation = to_collation.clone();
                    was
                })
            }),
            // The copy takes each value as it stands, with no expression.
            ColumnChange::AlterColumnType { .. } => unfit(),
            ColumnChange::AlterColumnNullability {
                column,
                to_nullable,
                ..
            } => Box::new(move |t: &mut Table| {
                t.columns.get_mut(&column.name).is_some_and(|found| {
                    let was = found.nullable != *to_nullable;
                    found.nullable = *to_nullable;
                    was
                })
            }),
            ColumnChange::AlterColumnDefault {
                column, from, to, ..
            } => Box::new(move |t: &mut Table| {
                t.columns.get_mut(&column.name).is_some_and(|found| {
                    let was = match &found.value_source {
                        ValueSource::None => from.is_none(),
                        ValueSource::Default(text) => from.as_ref() == Some(text),
                        ValueSource::Identity(_)
                        | ValueSource::Sequence(_)
                        | ValueSource::Generated(_) => false,
                    };
                    found.value_source = to.clone().map_or(ValueSource::None, ValueSource::Default);
                    was
                })
            }),
            ColumnChange::SetColumnDeprecated { column, reason, .. } => {
                Box::new(move |t: &mut Table| {
                    t.columns
                        .get_mut(&column.name)
                        .map(|found| found.deprecated = reason.clone())
                        .is_some()
                })
            }
            ColumnChange::RenameColumn { .. }
            | ColumnChange::AlterColumnExpression { .. }
            | ColumnChange::AddComputedColumn { .. }
            | ColumnChange::DropComputedColumn { .. }
            | ColumnChange::AlterColumnNumbering { .. } => return None,
        },
        Change::Constraint(change) => match change {
            ConstraintChange::SetPrimaryKey { from, to, .. } => Box::new(move |t: &mut Table| {
                let was = t.primary_key == *from;
                t.primary_key.clone_from(to);
                was
            }),
            ConstraintChange::AddUnique {
                name,
                constraint,
                clustered: false,
                ..
            } => Box::new(move |t: &mut Table| {
                t.unique.insert(name.clone(), constraint.clone()).is_none()
            }),
            ConstraintChange::AddUnique { .. } => unfit(),
            ConstraintChange::DropUnique { name, .. } => {
                Box::new(move |t: &mut Table| t.unique.remove(name).is_some())
            }
            ConstraintChange::AddForeignKey {
                name, constraint, ..
            } => Box::new(move |t: &mut Table| {
                let key = (**constraint).clone();
                t.foreign_keys.insert(name.clone(), key).is_none()
            }),
            ConstraintChange::DropForeignKey { name, .. } => {
                Box::new(move |t: &mut Table| t.foreign_keys.remove(name).is_some())
            }
            ConstraintChange::AddCheck {
                name, constraint, ..
            } => Box::new(move |t: &mut Table| {
                t.checks.insert(name.clone(), constraint.clone()).is_none()
            }),
            ConstraintChange::DropCheck { name, .. } => {
                Box::new(move |t: &mut Table| t.checks.remove(name).is_some())
            }
            ConstraintChange::SetExclusion { .. } => return None,
        },
        Change::Index(change) => match change {
            IndexChange::AddIndex {
                name,
                index,
                clustered: false,
                ..
            } => Box::new(move |t: &mut Table| {
                t.indexes.insert(name.clone(), (**index).clone()).is_none()
            }),
            IndexChange::AddIndex { .. } => unfit(),
            IndexChange::DropIndex { name, .. } => {
                Box::new(move |t: &mut Table| t.indexes.remove(name).is_some())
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
    Some((change.table()?, performs))
}

/// The table of a change a rebuild can perform.
fn foldable(change: &Change) -> Option<&TableName> {
    performed(change).map(|(table, _)| table)
}

/// The table a change rebuilds, if it is a rebuild.
fn rebuilt(change: &Change) -> Option<&TableName> {
    if let Change::Table(TableChange::RebuildTable { name, .. }) = change {
        Some(name)
    } else {
        None
    }
}

/// The position of the rebuild the change at `position` is a part of.
pub(crate) fn head_of(changes: &[PlannedChange], position: usize) -> Option<usize> {
    let table = foldable(&changes[position].change)?;
    for (at, before) in changes[..position].iter().enumerate().rev() {
        if let Some(name) = rebuilt(&before.change) {
            return (name == table).then_some(at);
        }
        if foldable(&before.change) != Some(table) {
            return None;
        }
    }
    None
}

/// The parts of the rebuild of `table` at `head`.
fn parts<'a>(
    changes: &'a [PlannedChange],
    head: usize,
    table: &'a TableName,
) -> impl Iterator<Item = &'a PlannedChange> {
    changes[head + 1..]
        .iter()
        .take_while(move |planned| foldable(&planned.change) == Some(table))
}

/// Refuses a change a rebuild would have to perform that stands apart from it:
/// written on its own it would act on the table before the copy or after, which
/// is not the plan that was reviewed.
pub(super) fn outside(changes: &[PlannedChange], position: usize) -> Result<(), DialectError> {
    let Some(table) = foldable(&changes[position].change) else {
        return Ok(());
    };
    if head_of(changes, position).is_none()
        && changes
            .iter()
            .any(|planned| rebuilt(&planned.change) == Some(table))
    {
        return Err(invalid(format!(
            "a change of `{}` stands apart from the rebuild of that table; the changes a rebuild \
             performs follow it with nothing between",
            table.shown()
        )));
    }
    Ok(())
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
        if guard.table_uid != *uid || guard.table != *name || guard.detach_from.is_some() {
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
    }) = &changes[head].change
    else {
        return Err(invalid("this change is not a table rebuild".to_owned()));
    };
    let shown = name.shown();
    if changes
        .iter()
        .filter(|planned| rebuilt(&planned.change) == Some(name))
        .count()
        > 1
    {
        return Err(invalid(format!("`{shown}` is rebuilt twice in one plan")));
    }
    let made = replayed(before, parts(changes, head, name))
        .map_err(|why| invalid(format!("the rebuild of `{shown}`: {why}")))?;
    if undescribed(&made) != undescribed(after) {
        return Err(invalid(format!(
            "the rebuild of `{shown}`: the changes that follow it do not make the whole difference \
             between the table as it stands and as it is declared"
        )));
    }

    let added: Vec<&ColumnName> = parts(changes, head, name)
        .filter_map(|planned| {
            if let Change::Column(ColumnChange::AddColumn { name, .. }) = &planned.change {
                Some(name)
            } else {
                None
            }
        })
        .collect();
    // The columns that stay keep the database's order, and new ones follow in
    // the declaration's (DEC-2950.28).
    let kept: Vec<&ColumnName> = before
        .columns
        .keys()
        .filter(|column| after.columns.contains_key(*column) && !added.contains(column))
        .collect();
    let mut written = (**after).clone();
    written.columns = kept
        .iter()
        .copied()
        .chain(after.columns.keys().filter(|column| !kept.contains(column)))
        .map(|column| (column.clone(), after.columns[column].clone()))
        .collect();

    // The name is validated as declared: validation keeps the intermediate
    // one's prefix from every table.
    if let Some(error) = validate::table(name, &written).into_iter().next() {
        return Err(error);
    }
    let from = qualified(name)?;
    let between = table::intermediate(uid, &name.schema);
    let to = qualified(&between)?;

    let mut create = table::body(&between, &written)?;
    create.creates.push(Created::Table(between.clone()));
    create.rebuild = Some(RebuildCheck {
        table: name.clone(),
        columns: before.columns.keys().cloned().collect(),
        indexes: before.indexes.keys().cloned().collect(),
        key_changes: key_columns(before) != key_columns(after),
        new_key: alias(after)
            .filter(|column| alias(before) != Some(*column) || added.contains(column))
            .map(|column| {
                if added.contains(&column) {
                    NewKey::Unfilled(column.clone())
                } else {
                    NewKey::From(column.clone())
                }
            }),
    });

    // Each row keeps its rowid. Where the new table has a key that *is* the
    // rowid, the key's column carries it and naming both would be two values
    // for one (DEC-2950.28).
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
    for column in &kept {
        columns.push(local(column.raw())?);
    }
    if columns.is_empty() {
        return Err(invalid(format!(
            "the rebuild of `{shown}`: no column of the table stays, so there is nothing to copy \
             its rows by"
        )));
    }
    let columns = columns.join(", ");

    let mut out = vec![
        create,
        statement(
            [
                "INSERT INTO ",
                &to,
                " (",
                &columns,
                ") SELECT ",
                &columns,
                " FROM ",
                &from,
            ]
            .concat(),
        ),
        statement(["DROP TABLE ", &from].concat()),
        // Without it the rename reads every view and trigger of the schema
        // again while one of them names the table that is gone.
        statement("PRAGMA legacy_alter_table = ON".to_owned()),
        statement(["ALTER TABLE ", &to, " RENAME TO ", &local(&name.name)?].concat())
            .renaming(between, name.clone()),
        statement("PRAGMA legacy_alter_table = OFF".to_owned()),
    ];
    for (index_name, def) in &written.indexes {
        out.push(index::create(name, index_name, def)?);
    }
    Ok(out)
}

/// The column that is the table's rowid, if its key is.
fn alias(table: &Table) -> Option<&ColumnName> {
    let [only] = &table.primary_key.as_ref()?.columns[..] else {
        return None;
    };
    table
        .columns
        .get(only)
        .is_some_and(|column| types::rowid_alias(&column.ty))
        .then_some(only)
}

fn key_columns(table: &Table) -> Option<&[ColumnName]> {
    table.primary_key.as_ref().map(|key| &key.columns[..])
}

fn undescribed(table: &Table) -> Table {
    let mut table = table.clone();
    table.description = None;
    for column in table.columns.values_mut() {
        column.description = None;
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
        if !performed(&planned.change).is_some_and(|(_, performs)| performs(&mut table)) {
            return Err(format!(
                "a change that follows it does not fit the table it was made from: {}",
                planned.change.subject()
            ));
        }
    }
    Ok(table)
}
