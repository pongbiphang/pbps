//! What the table rebuild asks of a database (item 8 of #2950). Nothing plans a
//! rebuild yet.
//!
//! [`precheck`] is what runs before a rebuild's first statement.
//!
//! A rebuild writes the table again from the model, so whatever the stored text
//! holds that the model does not would be gone, with no error. [`unrestatable`]
//! names it, so that a caller can refuse the rebuild by name instead.
//!
//! **The list holds the reasons known by name. It is not a proof that the
//! stored text can be written back**: an empty list says that none of them was
//! found. The proof, comparing what the rebuild would write with the stored
//! text, belongs with the code that writes it.

use std::collections::BTreeMap;

use pbps_db::DbError;
use pbps_db::sqlite::{Connection, Value};
use pbps_dialect::{NewKey, RebuildCheck, UniqueRule};
use pbps_model::escape::Escaped;
use pbps_model::{ColumnName, ForeignKey, Table, TableName};

use crate::catalog::facts::{self, Facts, IndexRow};
use crate::catalog::inventory::{self, ForeignKeyEntry};
use crate::catalog::text::{self, Kind, Marker, Place, TableText, Target};
use crate::catalog::{assemble_with_left_out, joined, read_raw};
use crate::emit::table::action;
use crate::pragma::{self, foreign_key_list, index_list, table_list, table_xinfo};
use crate::{ident, names, types};

/// Something of a table that a rebuild could not write again, and why. Names
/// are as the file has them, unescaped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unrestatable {
    pub object: Object,
    pub reason: Reason,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Object {
    Table(String),
    Column(String),
    Constraint {
        /// `primary key`, `unique constraint`, `check`, `foreign key` or
        /// `column constraint`.
        kind: &'static str,
        /// `None` where the file gives it no name.
        name: Option<String>,
        /// What tells it from the others where it has no name: a check's
        /// expression, else its columns.
        on: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reason {
    Strict,
    WithoutRowid,
    Autoincrement,
    /// A column's `COLLATE`.
    Collation,
    Generated,
    KeyCollation,
    KeyDirection,
    ConflictClause,
    Deferrable,
    Initially,
    Match,
    /// A `CHECK` that names its own table: the rebuild creates the table under
    /// another name, where SQLite refuses it (`no such column: t.a`).
    QualifiedCheck,
    /// A foreign key that names no parent column. The engine binds it to the
    /// parent's primary key, whatever that comes to be; written again it names
    /// the columns that are the key now. `parent` is the table as the clause
    /// names it: one column can carry two such clauses, and whose key moves
    /// is what the caller asks.
    ImplicitReference {
        parent: String,
    },
    /// A name on a `NOT NULL`, `NULL` or `DEFAULT`, which the model holds none
    /// of.
    ColumnConstraintName,
    /// A column with more than one `DEFAULT`: SQLite uses the last, and the
    /// others are in the stored text only.
    SupersededDefault,
    /// A primary key that is not the table's rowid in the file and would be
    /// once written again: the reader trims white space that SQLite keeps in
    /// a type name (`" integer "`), and writes no `WITHOUT ROWID`.
    RowidAlias,
    /// The reader left the constraint out; its reason.
    LeftOut(String),
    /// The reader does not read the table at all; its reason.
    NotRead(String),
}

/// What of the table `table` of `main` a rebuild could not restate, from the
/// stored text, the engine's indexes and the reader's own decisions. Three answers: an error where
/// the database cannot be read, `None` where `main` lists no such table (the
/// ledger's tables, views, indexes and triggers are not tables here, and
/// neither is `sqlite_master`, the other name of `sqlite_schema`), and a list,
/// empty where none of the reasons applies.
///
/// The list is what the rebuild cannot write back as stored. Which reasons
/// refuse is the caller's to decide: [`Reason::ImplicitReference`] is a loss
/// only where the parent's primary key moves.
///
/// Indexes and triggers are not in the list: each has stored text of its own.
///
/// The catalog is read in several statements, so a caller that acts on the
/// answer asks inside its transaction.
pub fn unrestatable(c: &Connection, table: &str) -> Result<Option<Vec<Unrestatable>>, DbError> {
    let raw = read_raw(c)?;
    let stored = raw.tables.iter().find(|t| ident::same(&t.name, table));
    let Some(name) = stored.map(|t| t.name.as_str()).or_else(|| {
        raw.virtuals
            .iter()
            .chain(&raw.intermediates)
            .map(String::as_str)
            .find(|name| ident::same(name, table))
    }) else {
        return unread(c, table);
    };
    let (pulled, left_out) = assemble_with_left_out(&raw);
    let mut found = Vec::new();
    // A table whose text cannot be tokenised is one the reader refused, and
    // says so below.
    if let Some(stored) = stored
        && let Ok(text) = text::table(&stored.name, &stored.sql)
    {
        marked(name, &text, &mut found);
    }
    found.extend(
        left_out
            .into_iter()
            .filter(|(of, _)| ident::same(of, name))
            .map(|(_, lost)| lost),
    );
    if let Some(stored) = stored
        && let Some(read) = pulled
            .schema
            .tables
            .get(&TableName::new("main", &stored.name))
    {
        found.extend(rowid_moved(&stored.facts, read));
    }
    Ok(Some(found))
}

/// Refuses a rebuild that would lose something in silence, or that is not on
/// the table it was planned for (DEC-2950.27). Asked inside the rebuild's
/// transaction, before its first statement, so that nothing has been written.
///
/// Every answer that cannot be read is a refusal.
pub fn precheck(c: &Connection, check: &RebuildCheck) -> Result<(), DbError> {
    let table = &check.table.name;
    let shown = check.table.shown();
    let refuse = |why: String| {
        Err(DbError::Refused(format!(
            "the rebuild of `{shown}`: {why}; nothing was changed"
        )))
    };
    // Dropping a table with enforcement on deletes the rows that cascade.
    let enforced = c.query("PRAGMA foreign_keys", &[])?;
    if enforced.first().map(|row| row.integer(0)).transpose()? != Some(0) {
        return refuse(
            "its statements run with foreign keys off, and this transaction does not".to_owned(),
        );
    }
    let Some(lost) = unrestatable(c, table)? else {
        return refuse("the database has no such table".to_owned());
    };
    if !lost.is_empty() {
        let lost: Vec<String> = lost.iter().map(described).collect();
        return refuse(format!(
            "the rebuild cannot write back what the table's own text holds: {}",
            lost.join("; ")
        ));
    }

    let columns = pragma::sorted(pragma::columns(c, table)?, |column| {
        column.integer(table_xinfo::CID)
    })?;
    let columns = columns
        .iter()
        .map(|column| column.text(table_xinfo::NAME))
        .collect::<Result<Vec<_>, _>>()?;
    let planned: Vec<&str> = check.columns.iter().map(ColumnName::raw).collect();
    if columns != planned {
        return refuse(format!(
            "its columns, in order, are ({}) and the plan was made for ({}); plan again",
            escaped(columns.iter().copied()),
            escaped(planned.iter().copied()),
        ));
    }

    // `DROP TABLE` takes the indexes and triggers with it.
    for index in pragma::indexes(c, table)? {
        let name = index.text(index_list::NAME)?;
        if index.text(index_list::ORIGIN)? == "c"
            && !check
                .indexes
                .iter()
                .any(|known| ident::same(known.raw(), name))
        {
            return refuse(format!(
                "the index `{}` is not one the declarations hold, and would be gone",
                Escaped(name)
            ));
        }
    }
    let triggers = c.query(
        "SELECT name, tbl_name FROM main.sqlite_schema WHERE type = 'trigger'",
        &[],
    )?;
    for trigger in &triggers {
        if ident::same(trigger.text(1)?, table) {
            return refuse(format!(
                "the table has the trigger `{}`, which a rebuild does not restore yet",
                Escaped(trigger.text(0)?)
            ));
        }
    }

    // A key that names no column of its parent binds to whatever the primary
    // key is: rewriting the parent with another moves it, without a word.
    if check.key_changes {
        for relation in pragma::tables(c)? {
            let child = relation.text(table_list::NAME)?;
            if relation.text(table_list::KIND)? != "table" {
                continue;
            }
            for key in pragma::foreign_keys(c, child)? {
                if ident::same(key.text(foreign_key_list::TABLE)?, table)
                    && key.optional_text(foreign_key_list::TO)?.is_none()
                {
                    return refuse(format!(
                        "its primary key changes, and a foreign key of `{}` references the table \
                         without naming a column, so it would move with the key",
                        Escaped(child)
                    ));
                }
            }
        }
    }

    let triggered = triggers
        .iter()
        .map(|trigger| trigger.text(1))
        .collect::<Result<Vec<_>, _>>()?;
    if let Some(why) = reordered(c, check, &triggered)? {
        return refuse(why);
    }
    if let Some(why) = rechecked(c, check)? {
        return refuse(why);
    }

    // A rowid given no value takes a number of its own, without an error.
    let from = ["main.", &quoted(table)?].concat();
    match &check.new_key {
        None => {}
        Some(NewKey::From(column)) => {
            let sql = [
                "SELECT 1 FROM ",
                &from,
                " WHERE ",
                &quoted(column.raw())?,
                " IS NULL LIMIT 1",
            ]
            .concat();
            if !c.query(&sql, &[])?.is_empty() {
                return refuse(format!(
                    "`{}` becomes the rowid and holds NULL, which SQLite would replace by a number",
                    column.shown()
                ));
            }
        }
        Some(NewKey::Unfilled(column)) => {
            let sql = ["SELECT 1 FROM ", &from, " LIMIT 1"].concat();
            if !c.query(&sql, &[])?.is_empty() {
                return refuse(format!(
                    "`{}` becomes the rowid and the rows have no value for it, which SQLite would \
                     number by itself",
                    column.shown()
                ));
            }
        }
    }
    Ok(())
}

/// The foreign keys of each table of `main`, in the order its text declares
/// them.
type Keys = BTreeMap<String, Vec<ForeignKeyEntry>>;

fn declares(written: &ForeignKey, stored: &ForeignKeyEntry) -> bool {
    let same = |a: &[ColumnName], b: &mut dyn Iterator<Item = Option<&String>>| {
        let b: Vec<_> = b.collect();
        a.len() == b.len()
            && a.iter()
                .zip(b)
                .all(|(a, b)| b.is_some_and(|b| ident::same(a.raw(), b)))
    };
    ident::same(&stored.parent, &written.references_table.name)
        && same(&written.columns, &mut stored.from.iter().map(Some))
        && same(
            &written.references_columns,
            &mut stored.to.iter().map(Option::as_ref),
        )
        && stored.on_delete == action(written.on_delete)
        && stored.on_update == action(written.on_update)
}

/// `table` and every table a change to its rows can reach through a key.
fn followers<'a>(keys: &'a Keys, table: &'a str) -> Vec<&'a str> {
    let mut reached = vec![table];
    let mut at = 0;
    while at < reached.len() {
        for (child, of_child) in keys {
            if of_child
                .iter()
                .any(|key| ident::same(&key.parent, reached[at]))
                && !reached.iter().any(|known| ident::same(known, child))
            {
                reached.push(child);
            }
        }
        at += 1;
    }
    reached
}

/// Whether two keys to one parent both act on one event, and not both only
/// refuse it. Of one child, such a pair can show its order to whatever sees the
/// state between them, which is not enumerated (DEC-2950.27).
fn both_act(a: &ForeignKeyEntry, b: &ForeignKeyEntry) -> bool {
    [(&a.on_delete, &b.on_delete), (&a.on_update, &b.on_update)]
        .into_iter()
        .any(|(x, y)| x != "NO ACTION" && y != "NO ACTION" && !(x == "RESTRICT" && y == "RESTRICT"))
}

/// For each of `stored`, the position in `written` of the one it stays, if any;
/// both in the order made. First each takes the one of its own name and
/// definition, a survivor; then one left over takes a free one of its
/// definition: a rename, or one with no name to go by. The rest are dropped,
/// changed or added. Both passes start from the one made last, which SQLite
/// takes first, so of several of one definition the place that shows is kept.
fn matched<S, W>(
    stored: &[S],
    written: &[W],
    named: impl Fn(&S, &W) -> bool,
    same: impl Fn(&S, &W) -> bool,
) -> Vec<Option<usize>> {
    let mut at = vec![None; stored.len()];
    let mut free = vec![true; written.len()];
    for by_name in [true, false] {
        for (s, item) in stored.iter().enumerate().rev() {
            if at[s].is_some() {
                continue;
            }
            at[s] = (0..written.len()).rev().find(|&w| {
                free[w] && same(item, &written[w]) && (!by_name || named(item, &written[w]))
            });
            if let Some(w) = at[s] {
                free[w] = false;
            }
        }
    }
    at
}

/// Why the rebuild would change the order SQLite acts on two keys in, where
/// that order can decide an outcome. It takes the child tables of a parent last
/// made first, and one child's keys in the order of its text: a rebuild writes
/// that text in the model's order and makes its table the newest.
fn reordered(
    c: &Connection,
    check: &RebuildCheck,
    triggered: &[&str],
) -> Result<Option<String>, DbError> {
    let table = check.table.name.as_str();
    let keys = inventory::read_all_foreign_keys(c, &inventory::read(c, &[])?.entries)?;
    let has_trigger = |tables: &[&str]| {
        tables
            .iter()
            .any(|t| triggered.iter().any(|on| ident::same(on, t)))
    };
    // Those the rebuild writes again as they are, with where it writes each. A
    // key the file holds no name for (the model's is a digest of its
    // definition) goes by its definition alone.
    let stored: Vec<&ForeignKeyEntry> = keys
        .iter()
        .filter(|(child, _)| ident::same(child, table))
        .flat_map(|(_, of_table)| of_table)
        .collect();
    let at = matched(
        &stored,
        &check.foreign_keys,
        |key, (name, _)| {
            let stored = key.name.as_deref();
            stored.is_some_and(|stored| ident::same(stored, name.raw()))
        },
        |key, (_, written)| declares(written, key),
    );
    let kept: Vec<(&ForeignKeyEntry, usize)> = stored
        .into_iter()
        .zip(at)
        .filter_map(|(key, at)| Some((key, at?)))
        .collect();
    if kept.is_empty() {
        return Ok(None);
    }

    for (stood, (first, at)) in kept.iter().enumerate() {
        for (second, then) in &kept[stood + 1..] {
            // Two of one definition show no order between themselves.
            if at > then
                && !declares(&check.foreign_keys[*then].1, first)
                && ident::same(&first.parent, &second.parent)
                && both_act(first, second)
            {
                let (a, b) = (&check.foreign_keys[*at].0, &check.foreign_keys[*then].0);
                return Ok(Some(format!(
                    "the foreign keys `{}` and `{}` reference `{}`, and the rebuild would declare \
                     them in the other order than the table holds them, which can change what a \
                     delete or an update there does; name them so that `{}` sorts before `{}`",
                    a.shown(),
                    b.shown(),
                    Escaped(&first.parent),
                    a.shown(),
                    b.shown()
                )));
            }
        }
    }

    // A table made after this one stops being the newer of the two.
    let newer = c.query(
        "SELECT name FROM main.sqlite_schema WHERE type = 'table' AND rowid > \
         (SELECT rowid FROM main.sqlite_schema WHERE type = 'table' AND name = ?1 COLLATE NOCASE)",
        &[Value::Text(table.to_owned())],
    )?;
    // Of two children, one's order shows to the other only through following
    // keys or a trigger. Asked only of a table that shares a parent.
    let mut mine = None;
    for other in newer {
        let other = other.text(0)?;
        let Some(shared) = keys
            .iter()
            .filter(|(child, _)| ident::same(child, other))
            .flat_map(|(_, of_other)| of_other)
            .find(|key| {
                kept.iter()
                    .any(|(own, _)| ident::same(&own.parent, &key.parent) && both_act(own, key))
            })
        else {
            continue;
        };
        let mine = mine.get_or_insert_with(|| followers(&keys, table));
        let theirs = followers(&keys, other);
        if theirs
            .iter()
            .any(|t| mine.iter().any(|m| ident::same(m, t)))
            || has_trigger(mine)
            || has_trigger(&theirs)
        {
            return Ok(Some(format!(
                "`{}` was made after this table and both have foreign keys to `{}`; the \
                 rebuild would make this table the newer one, which can change what a delete \
                 or an update there does, and it cannot keep that order yet",
                Escaped(other),
                Escaped(&shared.parent)
            )));
        }
    }
    Ok(None)
}

/// Whether the standing `index` is what `rule` makes.
fn makes(index: &IndexRow, rule: &UniqueRule) -> bool {
    match rule {
        UniqueRule::Constraint { columns, .. } => {
            index.origin != "c"
                && columns.len() == index.keys.len()
                && columns
                    .iter()
                    .zip(&index.keys)
                    .all(|(a, (b, ..))| b.as_deref().is_some_and(|b| ident::same(a.raw(), b)))
        }
        UniqueRule::Index { stands_as, .. } => {
            index.origin == "c"
                && stands_as
                    .iter()
                    .any(|stood| ident::same(stood.raw(), &index.name))
        }
    }
}

/// A constraint over the columns of an earlier one takes no second index.
fn repeats(earlier: &UniqueRule, rule: &UniqueRule) -> bool {
    match (earlier, rule) {
        (UniqueRule::Constraint { columns: a, .. }, UniqueRule::Constraint { columns: b, .. }) => {
            a.len() == b.len() && a.iter().zip(b).all(|(a, b)| ident::same(a.raw(), b.raw()))
        }
        (UniqueRule::Constraint { .. } | UniqueRule::Index { .. }, _) => false,
    }
}

/// Why the rebuild would have two standing uniqueness rules checked in the other
/// order. SQLite checks the one made last first, `PRAGMA index_list` lists them
/// in that order, and which is first can decide the row an upsert updates
/// (measured, DEC-2950.27).
fn rechecked(c: &Connection, check: &RebuildCheck) -> Result<Option<String>, DbError> {
    let table = &check.table.name;
    let rows = facts::indexes(c, table)?;
    let listed = pragma::sorted(pragma::indexes(c, table)?, |index| {
        index.integer(index_list::SEQ)
    })?;
    // Both in the order made.
    let mut stored = Vec::new();
    for index in listed.iter().rev() {
        let name = index.text(index_list::NAME)?;
        stored.extend(rows.iter().find(|row| row.unique && row.name == name));
    }
    let mut made: Vec<&UniqueRule> = Vec::new();
    for rule in &check.unique_rules {
        if !made.iter().any(|earlier| repeats(earlier, rule)) {
            made.push(rule);
        }
    }
    // A constraint's index is named by SQLite, so it goes by definition alone.
    let at = matched(
        &stored,
        &made,
        |index, rule| matches!(rule, UniqueRule::Index { name, .. } if ident::same(name.raw(), &index.name)),
        |index, rule| makes(index, rule),
    );
    let standing: Vec<(&IndexRow, usize)> = stored
        .into_iter()
        .zip(at)
        .filter_map(|(index, at)| Some((index, at?)))
        .collect();
    let shown = |index: &IndexRow| {
        if index.origin == "c" {
            format!("the index `{}`", Escaped(&index.name))
        } else {
            let columns = index
                .keys
                .iter()
                .filter_map(|(column, ..)| column.as_deref());
            format!("the key over ({})", escaped(columns))
        }
    };
    for (stood, (older, at)) in standing.iter().enumerate() {
        for (newer, then) in &standing[stood + 1..] {
            // Two of one definition show no order between themselves.
            if at < then || makes(older, made[*then]) {
                continue;
            }
            // Constraints stand before indexes in both, so the two are alike.
            let remedy = match (made[*at], made[*then]) {
                (UniqueRule::Index { name: first, .. }, UniqueRule::Index { name: then, .. })
                | (
                    UniqueRule::Constraint {
                        name: Some(first), ..
                    },
                    UniqueRule::Constraint {
                        name: Some(then), ..
                    },
                ) => format!(
                    "name them so that `{}` sorts before `{}`",
                    first.shown(),
                    then.shown()
                ),
                (UniqueRule::Constraint { .. } | UniqueRule::Index { .. }, _) => {
                    "it writes the primary key first, and cannot keep that order yet".to_owned()
                }
            };
            return Ok(Some(format!(
                "{} was made before {}, and the rebuild would make them the other way round; \
                 SQLite checks the one made last first, so an upsert could update another row; \
                 {remedy}",
                shown(older),
                shown(newer)
            )));
        }
    }
    Ok(None)
}

fn quoted(name: &str) -> Result<String, DbError> {
    ident::quote(name).map_err(|error| DbError::Refused(error.to_string()))
}

fn escaped<'a>(names: impl Iterator<Item = &'a str>) -> String {
    let names: Vec<String> = names.map(|name| Escaped(name).to_string()).collect();
    names.join(", ")
}

/// One thing a rebuild would lose, in the words of a refusal.
fn described(lost: &Unrestatable) -> String {
    let object = match &lost.object {
        Object::Table(name) => format!("table `{}`", Escaped(name)),
        Object::Column(name) => format!("column `{}`", Escaped(name)),
        Object::Constraint { kind, name, on } => match name {
            Some(name) => format!("{kind} `{}`", Escaped(name)),
            None => format!("{kind} on `{}`", Escaped(on)),
        },
    };
    let reason = match &lost.reason {
        Reason::Strict => "STRICT".to_owned(),
        Reason::WithoutRowid => "WITHOUT ROWID".to_owned(),
        Reason::Autoincrement => "AUTOINCREMENT".to_owned(),
        Reason::Collation => "COLLATE".to_owned(),
        Reason::Generated => "a generated column".to_owned(),
        Reason::KeyCollation => "a collation on a key column".to_owned(),
        Reason::KeyDirection => "a direction on a key column".to_owned(),
        Reason::ConflictClause => "an ON CONFLICT clause".to_owned(),
        Reason::Deferrable => "DEFERRABLE".to_owned(),
        Reason::Initially => "INITIALLY".to_owned(),
        Reason::Match => "MATCH".to_owned(),
        Reason::QualifiedCheck => "a check that names its own table".to_owned(),
        Reason::ImplicitReference { parent } => {
            format!("a reference to `{}` that names no column", Escaped(parent))
        }
        Reason::ColumnConstraintName => "a name on a column constraint".to_owned(),
        Reason::SupersededDefault => "a default another one replaces".to_owned(),
        Reason::RowidAlias => "a primary key that would change what the rowid is".to_owned(),
        Reason::LeftOut(why) => format!("left out of the model: {}", Escaped(why)),
        Reason::NotRead(why) => format!("not read: {}", Escaped(why)),
    };
    format!("{object}: {reason}")
}

/// The answer for a name the reader does not so much as list. SQLite's own
/// tables and a virtual table's shadow tables are there, which is not absent.
fn unread(c: &Connection, table: &str) -> Result<Option<Vec<Unrestatable>>, DbError> {
    for relation in pragma::tables(c)? {
        let name = relation.text(table_list::NAME)?;
        let kind = relation.text(table_list::KIND)?;
        if !ident::same(name, table)
            || kind == "view"
            || (kind == "table" && names::is_ledger(name))
        {
            continue;
        }
        let why = if kind == "shadow" {
            "a shadow table of a virtual table"
        } else {
            "one of SQLite's own tables"
        };
        return Ok(Some(vec![Unrestatable {
            object: Object::Table(name.to_owned()),
            reason: Reason::NotRead(why.to_owned()),
        }]));
    }
    Ok(None)
}

/// The key of `read`, what the reader holds, where it would be the rowid and
/// the stored one is not, or the other way round. A key the reader left out is
/// named for that already.
fn rowid_moved(facts: &Facts, read: &Table) -> Option<Unrestatable> {
    let key = read.primary_key.as_ref()?;
    let written = matches!(&key.columns[..], [only]
        if read.columns.get(only).is_some_and(|c| types::rowid_alias(&c.ty)));
    // Every primary key but the rowid has an index of its own.
    let stored = !facts.indexes.iter().any(|index| index.origin == "pk");
    (written != stored).then(|| Unrestatable {
        object: Object::Constraint {
            kind: "primary key",
            name: key.name.as_ref().map(|name| name.raw().to_owned()),
            on: joined(&key.columns),
        },
        reason: Reason::RowidAlias,
    })
}

/// What the text itself shows: each marker, and each constraint of `table` that
/// the text says more about than the rebuild writes.
fn marked(table: &str, text: &TableText, found: &mut Vec<Unrestatable>) {
    for m in &text.markers {
        let object = match m.target {
            Target::Table => Object::Table(table.to_owned()),
            Target::Column(at) => Object::Column(text.columns[at].clone()),
            Target::Constraint(at) => constraint(text, at),
        };
        let reason = match m.marker {
            Marker::Strict => Reason::Strict,
            Marker::WithoutRowid => Reason::WithoutRowid,
            Marker::Autoincrement => Reason::Autoincrement,
            Marker::Collate { .. } => Reason::Collation,
            Marker::Generated { .. } => Reason::Generated,
            Marker::KeyCollate { .. } => Reason::KeyCollation,
            Marker::KeyDirection { .. } => Reason::KeyDirection,
            Marker::Conflict(_) => Reason::ConflictClause,
            Marker::Deferrable { .. } => Reason::Deferrable,
            Marker::Initially(_) => Reason::Initially,
            Marker::Match { .. } => Reason::Match,
        };
        found.push(Unrestatable { object, reason });
    }
    for (at, column) in text.columns.iter().enumerate() {
        let defaults = text
            .constraints
            .iter()
            .filter(|c| c.place == Place::Column(at) && matches!(c.kind, Kind::Default { .. }));
        if defaults.count() > 1 {
            found.push(Unrestatable {
                object: Object::Column(column.clone()),
                reason: Reason::SupersededDefault,
            });
        }
    }
    for (at, c) in text.constraints.iter().enumerate() {
        let reason = match &c.kind {
            Kind::Check { expression } if text::qualifies(expression, table) => {
                Reason::QualifiedCheck
            }
            Kind::ForeignKey {
                parent,
                parent_columns,
                ..
            } if parent_columns.is_empty() => Reason::ImplicitReference {
                parent: parent.clone(),
            },
            Kind::NotNull | Kind::Null | Kind::Default { .. } if c.name.is_some() => {
                Reason::ColumnConstraintName
            }
            Kind::PrimaryKey { .. }
            | Kind::Unique { .. }
            | Kind::ForeignKey { .. }
            | Kind::Check { .. }
            | Kind::NotNull
            | Kind::Null
            | Kind::Default { .. } => continue,
        };
        found.push(Unrestatable {
            object: constraint(text, at),
            reason,
        });
    }
}

/// The constraint at `at` of the text.
fn constraint(text: &TableText, at: usize) -> Object {
    let c = &text.constraints[at];
    let (kind, columns) = match &c.kind {
        Kind::PrimaryKey { columns } => ("primary key", columns.join(", ")),
        Kind::Unique { columns } => ("unique constraint", columns.join(", ")),
        Kind::ForeignKey { columns, .. } => ("foreign key", columns.join(", ")),
        Kind::Check { expression } => ("check", expression.clone()),
        Kind::NotNull | Kind::Null | Kind::Default { .. } => (
            "column constraint",
            match c.place {
                Place::Column(column) => text.columns[column].clone(),
                Place::Table => String::new(),
            },
        ),
    };
    Object::Constraint {
        kind,
        name: c.name.clone(),
        on: columns,
    }
}

#[cfg(test)]
mod tests;
