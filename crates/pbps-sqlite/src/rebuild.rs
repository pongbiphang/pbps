//! What the table rebuild asks of a database (item 8 of #2950). Nothing plans a
//! rebuild yet.
//!
//! A rebuild writes the table again from the model, so whatever the stored text
//! holds that the model does not would be gone, with no error. [`unrestatable`]
//! names it, so that a caller can refuse the rebuild by name instead.

use pbps_db::DbError;
use pbps_db::sqlite::Connection;

use crate::catalog::text::{self, Kind, Marker, Place, TableText, Target};
use crate::catalog::{assemble_with_left_out, read_raw};
use crate::ident;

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
    /// the columns that are the key now.
    ImplicitReference,
    /// A name on a `NOT NULL`, `NULL` or `DEFAULT`, which the model holds none
    /// of.
    ColumnConstraintName,
    /// The reader left the constraint out; its reason.
    LeftOut(String),
    /// The reader does not read the table at all; its reason.
    NotRead(String),
}

/// What of the table `table` of `main` a rebuild could not restate, from the
/// stored text and the reader's own decisions. Three answers: an error where
/// the database cannot be read, `None` where it holds no such table (the
/// ledger's tables and views are not tables here), and a list, empty for a
/// table that can be written again whole.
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
            .map(String::as_str)
            .find(|name| ident::same(name, table))
    }) else {
        return Ok(None);
    };
    let left_out = assemble_with_left_out(&raw).1;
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
    Ok(Some(found))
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
    for (at, c) in text.constraints.iter().enumerate() {
        let reason = match &c.kind {
            Kind::Check { expression } if text::qualifies(expression, table) => {
                Reason::QualifiedCheck
            }
            Kind::ForeignKey { parent_columns, .. } if parent_columns.is_empty() => {
                Reason::ImplicitReference
            }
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
