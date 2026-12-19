//! Which columns a check, an index predicate or an index key reads, asked of the
//! bundled engine (DEC-3536.2).
//!
//! A scan of the text cannot tell a column from a call (`length(b)`), a type
//! (`CAST(b AS c)`) or a collation (`COLLATE c`): each is spelt like a name. The
//! engine can. The text is prepared, never run, as the `WHERE` of a `SELECT`
//! over a private, empty, in-memory table (DEC-3171.1, `docs/ARCHITECTURE.md`)
//! whose columns are the words of the text, and the authorizer reports each
//! column the compile reads. The words stand for the table's columns: a word
//! that is none is never read, and the one the caller asks about is a column of
//! the table whose text this is.
//!
//! Three answers, never two: the columns it reads (possibly none: a constant
//! check), and "cannot say" where the engine will not prepare the text (an
//! unknown function, a name qualified by a table, a subquery, a second
//! statement) or the text cannot be tokenized. The caller then keeps the scan.
//! An error never reads as "nothing".

use std::collections::BTreeSet;

use pbps_db::sqlite::{AuthEvent, Connection};

use crate::emit::closed;
use crate::{catalog::text, lexis};

/// What the engine says a text reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Reads {
    /// The columns it reads, ASCII-lowercased as SQLite folds names.
    Columns(BTreeSet<String>),
    /// The engine would not prepare the text, or it cannot be read.
    CannotSay,
}

/// The table every question is asked of; no declared table can be confused
/// with it, since the database holds nothing else.
const PROBE: &str = "probe";

/// The engine's answer to whether `text` reads the column `column`, or `None`
/// where it cannot say.
pub(crate) fn reads_column(text: &str, column: &str) -> Option<bool> {
    match columns_read(text) {
        Reads::Columns(read) => Some(read.contains(&column.to_ascii_lowercase())),
        Reads::CannotSay => None,
    }
}

/// The columns `text` reads, by the engine.
pub(crate) fn columns_read(text: &str) -> Reads {
    let text = closed(text);
    if !lexis::has_token(&text) || !lexis::is_one_expression(&text) {
        return Reads::CannotSay;
    }
    let Some(words) = text::words(&text) else {
        return Reads::CannotSay;
    };
    // One column for each word, a name once as SQLite folds case.
    let mut seen = BTreeSet::new();
    let columns: Vec<String> = words
        .into_iter()
        .filter(|word| seen.insert(word.to_ascii_lowercase()))
        .collect();
    if columns.is_empty() || columns.len() > 1000 {
        // A constant reads nothing, and says so without the engine.
        return if columns.is_empty() {
            Reads::Columns(BTreeSet::new())
        } else {
            Reads::CannotSay
        };
    }
    let quoted = |name: &str| format!("\"{}\"", name.replace('"', "\"\""));
    let table = format!(
        "CREATE TABLE {PROBE} ({})",
        columns
            .iter()
            .map(|c| quoted(c))
            .collect::<Vec<_>>()
            .join(", ")
    );
    let Ok(mut db) = Connection::open_in_memory() else {
        return Reads::CannotSay;
    };
    if db.execute_batch(&table).is_err() {
        return Reads::CannotSay;
    }
    let sql = format!("SELECT 1 FROM {PROBE} WHERE ({text}\n)");
    let mut selects = 0usize;
    let audit = db.prepare_authorized(&sql, move |event| match event {
        AuthEvent::Select => {
            selects += 1;
            if selects == 1 {
                Ok(())
            } else {
                Err("a subquery".to_owned())
            }
        }
        AuthEvent::Read {
            table, accessor, ..
        } if accessor.is_none() && table.eq_ignore_ascii_case(PROBE) => Ok(()),
        AuthEvent::Function { .. } => Ok(()),
        AuthEvent::Read { .. } | AuthEvent::Other(_) => Err("not a column read".to_owned()),
    });
    match audit {
        Ok(audit) => Reads::Columns(
            audit
                .events
                .into_iter()
                .filter_map(|event| match event {
                    AuthEvent::Read { column, .. } if !column.is_empty() => {
                        Some(column.to_ascii_lowercase())
                    }
                    AuthEvent::Read { .. }
                    | AuthEvent::Select
                    | AuthEvent::Function { .. }
                    | AuthEvent::Other(_) => None,
                })
                .collect(),
        ),
        Err(_) => Reads::CannotSay,
    }
}

#[cfg(test)]
mod tests;
