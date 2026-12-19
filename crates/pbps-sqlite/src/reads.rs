//! Whether a check, an index predicate or an index key holds a column, asked of
//! the bundled engine by the question itself (DEC-3536.2).
//!
//! A scan of the text cannot tell a column from a call (`length(b)`), a type
//! (`CAST(b AS c)`) or a collation (`COLLATE c`): each is spelt like a name. The
//! engine can, and what the callers ask is whether it still accepts the text
//! when the column is gone. So that is what is run, on a private, empty,
//! in-memory database (DEC-3171.1, `docs/ARCHITECTURE.md`): a table whose
//! columns are the words of the text and a spare, the text held as a check, as
//! an index predicate or as an index key, and then `ALTER TABLE .. DROP COLUMN`
//! of the asked column. `DROP COLUMN` resolves the text again in the engine's
//! rename mode, which folds nothing away (`0 AND c` still names `c`), so it
//! answers where a compile of a `SELECT` does not.
//!
//! Three answers, never two: the drop is accepted (not held), the engine
//! refuses it for a name that is gone (held), and anything else (the text will
//! not be held by the table or the index, another error, a text that is not one
//! expression, a name qualified by a table) is "cannot say", and the caller
//! keeps the scan, the stricter way. An error never reads as "not held".

use std::collections::BTreeSet;

use pbps_db::sqlite::Connection;

use crate::emit::closed;
use crate::{catalog::text, lexis};

/// What the engine says of a text and a column.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Hold {
    /// The engine drops the column with the text standing.
    NotHeld,
    /// The engine refuses the drop: the text names the column.
    Held,
    /// No answer; the scan decides.
    CannotSay,
}

/// Whether `text` holds `column`, by the engine, or `None` where it cannot say.
pub(crate) fn holds_column(text: &str, column: &str) -> Option<bool> {
    match hold(text, column) {
        Hold::Held => Some(true),
        Hold::NotHeld => Some(false),
        Hold::CannotSay => None,
    }
}

/// The three ways a text can be held, each of which the engine drops a column
/// from beside: they must agree, over those that take the text at all.
pub(crate) fn hold(text: &str, column: &str) -> Hold {
    let text = closed(text);
    if !lexis::has_token(&text) || !lexis::is_one_expression(&text) {
        return Hold::CannotSay;
    }
    let Some(words) = text::words(&text) else {
        return Hold::CannotSay;
    };
    let mut seen = BTreeSet::new();
    let columns: Vec<String> = words
        .into_iter()
        .filter(|word| seen.insert(word.to_ascii_lowercase()))
        .collect();
    // The asked column must be one the text spells, as the scan reads it: any
    // other spelling (a string, a qualifier) is no question of this probe.
    let Some(asked) = columns
        .iter()
        .find(|word| word.eq_ignore_ascii_case(column))
        .cloned()
    else {
        return Hold::CannotSay;
    };
    if columns.len() > 1000 {
        return Hold::CannotSay;
    }
    // A column no text can spell, so that the table keeps a column when the
    // asked one goes and the asked one is never a table's last: plain columns
    // only, so the engine has no other reason to refuse the drop.
    let mut spare = String::from("spare");
    while seen.contains(&spare) {
        spare.push('_');
    }
    let quoted = |name: &str| format!("\"{}\"", name.replace('"', "\"\""));
    let list: Vec<String> = columns.iter().map(|c| quoted(c)).collect();
    let list = [list, vec![quoted(&spare)]].concat().join(", ");
    let holders = [
        // A check holds the text as the table's own.
        format!("CREATE TABLE p ({list}, CHECK ({text}\n))"),
        // A predicate and a key are the index's, over the table's spare column.
        format!(
            "CREATE TABLE p ({list}); CREATE INDEX i ON p ({}) WHERE ({text}\n)",
            quoted(&spare)
        ),
        format!("CREATE TABLE p ({list}); CREATE INDEX i ON p ((({text}\n)))"),
    ];
    // One connection for the three, the table made and dropped again for each.
    let Ok(db) = Connection::open_in_memory() else {
        return Hold::CannotSay;
    };
    let answers: Vec<Hold> = holders
        .iter()
        .filter_map(|create| {
            let answer = dropped(&db, create, &asked);
            // A table that was never made leaves nothing to drop.
            let _ = db.execute_batch("DROP TABLE IF EXISTS p");
            answer
        })
        .collect();
    match answers.split_first() {
        Some((first, rest)) if rest.iter().all(|other| other == first) => *first,
        _ => Hold::CannotSay,
    }
}

/// What the engine does with the drop of `asked` from the table `p` made by
/// `create`: `None` where `create` is refused, which is no answer about the drop.
fn dropped(db: &Connection, create: &str, asked: &str) -> Option<Hold> {
    db.execute_batch(create).ok()?;
    let sql = format!(
        "ALTER TABLE p DROP COLUMN \"{}\"",
        asked.replace('"', "\"\"")
    );
    Some(match db.execute_batch(&sql) {
        Ok(()) => Hold::NotHeld,
        Err(error) if names_it(&error.to_string(), asked) => Hold::Held,
        Err(_) => Hold::CannotSay,
    })
}

/// The words the bundled engine (3.54.1) refuses a drop in when the text still
/// names the column: `error in table p after drop column: no such column: C`
/// for a check, `error in index i ...` for a predicate or a key, and the column
/// followed by `- should this be a string literal in single-quotes?` where the
/// text spells it in double quotes. A test pins them, so that a library that
/// words them otherwise fails there and does not turn "held" into "cannot say"
/// unseen. Any other error (`cannot drop rowid alias: oid` among them) is no
/// answer.
const AFTER: &str = " after drop column: no such column: ";
const QUOTED: &str = " - should this be a string literal in single-quotes?";

/// Whether the engine's words say the drop left a text naming `asked`.
fn names_it(message: &str, asked: &str) -> bool {
    let Some((head, name)) = message.split_once(AFTER) else {
        return false;
    };
    let name = name.strip_suffix(QUOTED).unwrap_or(name);
    (head == "error in table p" || head == "error in index i")
        && name.trim_matches('"').eq_ignore_ascii_case(asked)
}

#[cfg(test)]
mod tests;
