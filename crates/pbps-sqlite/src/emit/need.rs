//! Which changes need the table rebuilt (item 8 of #2950, DEC-2950.29).
//!
//! One question, asked in one place: a change SQLite has no statement for. The
//! emitter, the drop-blocker check and the differ's fold pass all ask it here,
//! so that a form the engine gains or a refusal it makes is decided once. What
//! a rebuild may *perform* is another question, answered by
//! [`super::table_rebuild`]; every change named here is in that set (a test
//! pins it), and the set is larger (a nullability change is in it and has an
//! in-place form).
//!
//! Each form below was measured on the library the project bundles (the
//! 2026-12-03 experiments E4, E6, E7, E13, E15, E17 and the probes of #2950
//! item 8's third pull request); the facts sit beside the arm.

use pbps_dialect::AddedByRebuild;
use pbps_model::escape::Escaped;
use pbps_model::{
    Change, Column, ColumnChange, ColumnName, ConstraintChange, PlannedChange, TableChange,
    TableName, ValueSource,
};

use super::{closed, is_rowid_name};
use crate::{names, validate};

/// Why the change needs a rebuild, in the words of the refusal that says so;
/// `None` when SQLite has a statement for it, or when no rebuild would do it
/// either (the emitter refuses those on their own terms).
///
/// An `AddForeignKey` on a table the same plan creates is written inside that
/// `CREATE TABLE` and needs nothing: only a caller that sees the whole plan
/// knows ([`written_inside_create`], which the emitter and the drop-blocker check
/// ask), so the fold pass leaves such a key out.
pub(crate) fn reason(change: &Change) -> Option<String> {
    match change {
        Change::Column(change) => column(change),
        Change::Constraint(change) => constraint(change),
        Change::Table(_)
        | Change::TableProperty(_)
        | Change::Partition(_)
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
    }
}

/// Whether `change` is a foreign key the plan writes inside the `CREATE TABLE`
/// of a table it creates, which needs nothing of its own: SQLite lets a
/// `CREATE` reference a table that is not there yet (measured). The differ
/// plans a new table's keys apart from its `CREATE`, because other engines add
/// them once every table exists, so [`reason`] names them and only a caller that
/// sees the whole plan can say they are not a rebuild's. The emitter and the
/// drop-blocker check both ask here. The primary key and the unique constraints
/// of a new table are never planned apart, so no other change is in this case.
pub(crate) fn written_inside_create(changes: &[PlannedChange], change: &Change) -> bool {
    let Some(table) = key_added_to(change) else {
        return false;
    };
    changes
        .iter()
        .any(|planned| creates(&planned.change, table))
}

/// The tables a plan creates, collected once, for the caller that asks
/// [`written_inside_create`] of every change: one pass over the plan instead of
/// one per key.
pub(crate) struct Created<'a>(std::collections::HashSet<&'a TableName>);

impl<'a> Created<'a> {
    pub(crate) fn of(changes: &'a [PlannedChange]) -> Self {
        Self(
            changes
                .iter()
                .filter_map(|planned| {
                    if let Change::Table(TableChange::CreateTable { name, .. }) = &planned.change {
                        return Some(name);
                    }
                    None
                })
                .collect(),
        )
    }

    /// [`written_inside_create`] for the plan these were collected from.
    pub(crate) fn hold_the_key(&self, change: &Change) -> bool {
        key_added_to(change).is_some_and(|table| self.0.contains(table))
    }
}

/// The table an `AddForeignKey` adds its key to: the only change a new table's
/// `CREATE` writes that the differ planned apart.
fn key_added_to(change: &Change) -> Option<&TableName> {
    if let Change::Constraint(ConstraintChange::AddForeignKey { table, .. }) = change {
        return Some(table);
    }
    None
}

fn creates(change: &Change, table: &TableName) -> bool {
    matches!(change, Change::Table(TableChange::CreateTable { name, .. }) if name == table)
}

pub(super) fn column(change: &ColumnChange) -> Option<String> {
    match change {
        // No `ALTER COLUMN ... TYPE` or `SET/DROP DEFAULT`: a syntax error (P1, P2).
        ColumnChange::AlterColumnType { column, .. } => {
            Some(format!("changing the type of the column `{}`", column.shown()))
        }
        ColumnChange::AlterColumnDefault { column, .. } => Some(format!(
            "changing the default of the column `{}`",
            column.shown()
        )),
        ColumnChange::AddColumn {
            table,
            name,
            column,
            ..
        } => add_column(table, name, column),
        // In place: `RENAME COLUMN` (a name to or from a rowid name is refused by
        // the engine and by no rebuild either, so it is the rename's refusal);
        // `DROP COLUMN`, except of a column named like the rowid, which SQLite
        // refuses (above; a key, unique or foreign-key column comes with the
        // change that releases it); nullability goes by `NOT NULL` text only
        // inside a rebuild, and stays the rebuild's part, not its reason.
        ColumnChange::DropColumn { column, .. } if is_rowid_name(column.name.raw()) => Some(
            rowid_refusal(&format!("dropping the column `{}`", column.shown()), false),
        ),
        ColumnChange::RenameColumn { .. }
        | ColumnChange::DropColumn { .. }
        | ColumnChange::AlterColumnNullability { .. }
        | ColumnChange::SetColumnDeprecated { .. }
        // Not a rebuild's to write, on any engine form SQLite has.
        | ColumnChange::AlterColumnExpression { .. }
        | ColumnChange::AddComputedColumn { .. }
        | ColumnChange::DropComputedColumn { .. }
        | ColumnChange::AlterColumnNumbering { .. } => None,
    }
}

/// The refusal of a change of a column named like the rowid, said once for the
/// emitter and the differ (DEC-3544.10). `what` is the change in words, and
/// `adds` whether it adds the column (the table a rebuild would write then has
/// one) or drops it. Two facts and no route: the engine refuses the
/// statement on every table that has a rowid, and no rebuild is planned
/// because a table written with (or without) such a column makes a check, an
/// index predicate, a view or a trigger that spells the name read the other
/// thing. Nothing of the table's own objects is read to say it.
fn rowid_refusal(what: &str, adds: bool) -> String {
    let (verb, with, reads) = if adds {
        ("add", "with", "the column where it read the row's number")
    } else {
        (
            "drop",
            "without",
            "the row's number where it read the column",
        )
    };
    format!(
        "{what}: SQLite refuses to {verb} a column named rowid, _rowid_ or oid, and no rebuild \
         is planned for it, because in a table rebuilt {with} such a column a check, an index \
         predicate, a view or a trigger of the table that spells the name reads {reads}"
    )
}

/// The refusal of a rename to or from a name of the rowid (DEC-3544.10).
pub(crate) fn rowid_rename_refusal() -> String {
    "renaming a column to or from rowid, _rowid_ or oid: SQLite refuses to rename a column to or \
     from such a name, and no rebuild is planned for it, because a table rebuilt with a column \
     under such a name, or without one, makes a check, an index predicate, a view or a trigger \
     of the table that spells the name read the column where it read the row's number, or the \
     reverse"
        .to_owned()
}

/// Why no rebuild is planned for `change`, where the engine refuses its
/// statement and a rebuild would move what the table's readers read: a column
/// named like the rowid added or dropped. `None` for every other change,
/// including the ones [`reason`] sends to a rebuild.
pub(crate) fn no_rebuild_reason(change: &Change) -> Option<String> {
    let Change::Column(change) = change else {
        return None;
    };
    no_rebuild_reason_of(change)
}

/// [`no_rebuild_reason`] of a column change, for the emitter that holds one.
pub(crate) fn no_rebuild_reason_of(change: &ColumnChange) -> Option<String> {
    let rowid = matches!(change, ColumnChange::AddColumn { name, .. } if is_rowid_name(name.raw()))
        || matches!(change, ColumnChange::DropColumn { column, .. } if is_rowid_name(column.name.raw()));
    if rowid { column(change) } else { None }
}

/// `ADD COLUMN` is taken only when SQLite does not look at the rows: measured,
/// it refuses the names `rowid`, `_rowid_` and `oid` (P6g), a default that is
/// `CURRENT_TIMESTAMP` or any expression (P6b, P6c), and a `NOT NULL` column with
/// no non-NULL default, which it takes only on an empty table (P6d, P6e) and a
/// plan cannot know (the maintainer's answer M5: plan the rebuild, and its copy
/// refuses a table that has rows).
fn add_column(table: &TableName, name: &ColumnName, column: &Column) -> Option<String> {
    // Built only where a reason is said: this is asked of every column a plan
    // adds, and most need no rebuild.
    let shown = || format!("{}.{}", table.shown(), name.shown());
    if is_rowid_name(name.raw()) {
        return Some(rowid_refusal(
            &format!("adding the column `{}`", shown()),
            true,
        ));
    }
    // A source the engine has no form of is the emitter's own refusal.
    let default = match &column.value_source {
        ValueSource::None => None,
        ValueSource::Default(text) => Some(closed(text)),
        ValueSource::Identity(_) | ValueSource::Sequence(_) | ValueSource::Generated(_) => {
            return None;
        }
    };
    let constant = default.as_deref().map(validate::default_constant);
    if let (Some(text), Some(None)) = (&default, &constant) {
        let (shown, text) = (shown(), Escaped(text));
        return Some(format!(
            "adding the column `{shown}` with the default `{text}`: ADD COLUMN refuses CURRENT_TIME, CURRENT_DATE, CURRENT_TIMESTAMP and every expression as a default"
        ));
    }
    (!column.nullable && !fills(column)).then(|| {
        let shown = shown();
        format!(
            "adding the NOT NULL column `{shown}` without a default: SQLite takes it only on an empty table. Give the column a default if the table has rows"
        )
    })
}

/// What the rebuild's copy does with `change`, an added column that needs the
/// rebuild only because it is `NOT NULL` with nothing to fill the rows, or
/// because of its default: asked again nullable and with no default, it needs
/// none. A name of the rowid needs one either way, so it is none of these
/// (DEC-3544.5, DEC-3544.6, DEC-3544.8). The one answer of the differ, the copy
/// and the plan's note. `after` is the table as written: the column that is its
/// rowid alias is the table's key, which the rows have no value for.
pub(crate) fn written_by_the_rebuild(
    change: &Change,
    after: Option<&pbps_model::Table>,
) -> Option<AddedByRebuild> {
    let Change::Column(ColumnChange::AddColumn { name, column, .. }) = change else {
        return None;
    };
    let mut bare = change.clone();
    if let Change::Column(ColumnChange::AddColumn { column, .. }) = &mut bare {
        column.nullable = true;
        column.value_source = ValueSource::None;
    }
    if reason(change).is_none() || reason(&bare).is_some() {
        return None;
    }
    if after.and_then(super::table_rebuild::alias) == Some(name) {
        return Some(AddedByRebuild::Key);
    }
    let ValueSource::Default(text) = &column.value_source else {
        return Some(AddedByRebuild::Nothing);
    };
    // A default `ADD COLUMN` refuses (the only other reason than a `NOT NULL`
    // nothing fills) is what the copy uses, or gives NULL where it may.
    Some(if validate::default_constant(&closed(text)).is_some() {
        AddedByRebuild::Nothing
    } else if column.nullable {
        AddedByRebuild::Null
    } else {
        AddedByRebuild::Default
    })
}

/// Whether `ADD COLUMN` gives the rows that stand a value: the column has a
/// constant default other than NULL.
pub(super) fn fills(column: &Column) -> bool {
    let ValueSource::Default(text) = &column.value_source else {
        return false;
    };
    validate::default_constant(&closed(text)).is_some_and(|text| !text.eq_ignore_ascii_case("null"))
}

pub(super) fn constraint(change: &ConstraintChange) -> Option<String> {
    match change {
        // `ADD CONSTRAINT` takes only a check (P4a-P4d); `DROP CONSTRAINT` of a
        // key or a unique says `constraint may not be dropped` (P5c, P5d).
        ConstraintChange::SetPrimaryKey { table, .. } => Some(format!(
            "changing the primary key of the table `{}`",
            table.shown()
        )),
        ConstraintChange::AddUnique { table, name, .. } => Some(format!(
            "adding the unique constraint `{}` on the table `{}`",
            name.shown(),
            table.shown()
        )),
        ConstraintChange::DropUnique { table, name } => Some(format!(
            "dropping the unique constraint `{}` on the table `{}`",
            name.shown(),
            table.shown()
        )),
        ConstraintChange::AddForeignKey { table, name, .. } => Some(format!(
            "adding the foreign key `{}` on the table `{}`",
            name.shown(),
            table.shown()
        )),
        // A name this tool made for an unnamed constraint is not one SQLite
        // knows: `DROP CONSTRAINT` finds nothing (P5e). A named one drops in
        // place (P5a, P5b).
        ConstraintChange::DropCheck { table, name }
        | ConstraintChange::DropForeignKey { table, name }
            if names::is_synthetic(name.raw()) =>
        {
            Some(format!(
                "dropping the constraint `{}` on the table `{}`, which the file leaves unnamed and \
                 this tool named; SQLite can drop a constraint only by a name it holds",
                name.shown(),
                table.shown()
            ))
        }
        ConstraintChange::DropCheck { .. }
        | ConstraintChange::DropForeignKey { .. }
        | ConstraintChange::AddCheck { .. }
        | ConstraintChange::SetExclusion { .. } => None,
    }
}
