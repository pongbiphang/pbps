//! Whether a check, an index predicate or an index key holds a column, asked of
//! the bundled engine by the question itself (DEC-3536.2).
//!
//! A scan of the text cannot tell a column from a call (`length(b)`), a type
//! (`CAST(b AS c)`) or a collation (`COLLATE c`): each is spelt like a name. The
//! engine can: it binds each name of the text to a column or to something else
//! (a function, a type, a string, the Boolean literal `true`, the rowid), and
//! it rewrites exactly the tokens it bound to a column when the column is
//! renamed. So that is what is asked, on a private, empty, in-memory database
//! (DEC-3171.1, `docs/ARCHITECTURE.md`): a table whose columns are the words of
//! the text and a spare, the text held as a check, as an index predicate or as
//! an index key, the asked column renamed to a name no text spells, and the
//! stored text read back from `sqlite_schema`. A text the engine rewrote holds
//! the column; one it left byte for byte does not. A drop is not the question:
//! a text can compile again without the column with another meaning (`true`
//! binds to a column of that name while it stands and is the literal when it is
//! gone), so an accepted drop proves nothing.
//!
//! Three answers, never two: rewritten (held), untouched (not held), and
//! anything else (a holder that will not take the text, a rename the engine
//! refuses, a stored text that is not the one written, a text that is not one
//! expression, a name qualified by a table) is "cannot say", and the caller
//! keeps the scan, the stricter way. An error never reads as "not held".

use std::collections::BTreeSet;

use pbps_db::sqlite::Connection;

use crate::emit::closed;
use crate::{catalog::text, lexis};

/// What the engine says of a text and a column.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Hold {
    /// The engine leaves the text as it was when the column is renamed.
    NotHeld,
    /// The engine rewrites the text: it binds a name of it to the column.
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

/// The three ways a text can be held, each of which the engine renames a column
/// beside: they must agree, over those that take the text at all.
pub(crate) fn hold(text: &str, column: &str) -> Hold {
    hold_in(text, None, None, column)
}

/// What the engine binds of `column` in `text` over the columns `state` (names
/// only: binding does not depend on a type or a constraint, measured), where
/// `hold` makes every word a column. A word that is no column of the state is
/// bound to something else or to nothing: [`Hold::NotHeld`] where the engine
/// takes the text so, and [`Hold::CannotSay`] where it does not (a bare name
/// of no column is an error, DEC-3540.1).
///
/// The text is held as what it is (`kind`): the engine takes a call in a check
/// that an index refuses, so a check is asked of a `CHECK` alone, a predicate
/// of a `WHERE` and a key as a key.
pub(crate) fn binds(
    kind: pbps_dialect::KeptText,
    text: &str,
    state: &[&str],
    column: &str,
) -> Hold {
    hold_in(text, Some(state), Some(kind), column)
}

/// `kind` is `None` where the text's kind is not known (`holds_column`): the
/// three holders then answer together.
fn hold_in(
    text: &str,
    state: Option<&[&str]>,
    kind: Option<pbps_dialect::KeptText>,
    column: &str,
) -> Hold {
    use pbps_dialect::KeptText;
    let text = closed(text);
    if !lexis::has_token(&text) || !lexis::is_one_expression(&text) {
        return Hold::CannotSay;
    }
    let Some(words) = text::words(&text) else {
        return Hold::CannotSay;
    };
    let mut seen = BTreeSet::new();
    let words: Vec<String> = words
        .into_iter()
        .filter(|word| seen.insert(word.to_ascii_lowercase()))
        .collect();
    // The columns of the probe: every word, or the words the state has.
    let columns: Vec<String> = words
        .iter()
        .filter(|word| {
            state.is_none_or(|state| state.iter().any(|name| name.eq_ignore_ascii_case(word)))
        })
        .cloned()
        .collect();
    // The asked column must be one the text spells, as the scan reads it: any
    // other spelling (a string, a qualifier) is no question of this probe.
    let Some(asked) = words
        .iter()
        .find(|word| word.eq_ignore_ascii_case(column))
        .cloned()
    else {
        return Hold::CannotSay;
    };
    let standing = columns.contains(&asked);
    if columns.len() > 1000 {
        return Hold::CannotSay;
    }
    // A column no text can spell, so that the table always holds another, and
    // plain columns only, so the engine has no other reason to refuse a rename.
    let mut spare = String::from("spare");
    while seen.contains(&spare) {
        spare.push('_');
    }
    let quoted = |name: &str| format!("\"{}\"", name.replace('"', "\"\""));
    let list: Vec<String> = columns.iter().map(|c| quoted(c)).collect();
    let list = [list, vec![quoted(&spare)]].concat().join(", ");
    // A name no text spells, for the engine to bind to the column instead.
    let mut fresh = String::from("renamed");
    while seen.contains(&fresh) || fresh == spare {
        fresh.push('_');
    }
    // The control: the spare column renamed first, to a name no text spells.
    // Whatever a rename does to the text whatever it binds (a dangling
    // double-quoted word is written in single quotes) is done by that rename,
    // and is the baseline the asked column's rename is compared with.
    let mut control = String::from("control");
    while seen.contains(&control) || control == spare || control == fresh {
        control.push('_');
    }
    // The column list after the control rename, and after the asked one too.
    let listed = |asked_as: &str| -> String {
        let named: Vec<String> = columns
            .iter()
            .map(|c| quoted(if *c == asked { asked_as } else { c }))
            .collect();
        [named, vec![quoted(&control)]].concat().join(", ")
    };
    let (controlled_list, renamed_list) = (listed(&asked), listed(&fresh));
    let holders = [
        // A check holds the text as the table's own: what stands between the
        // column list and the closing is the text.
        (
            KeptText::Check,
            Holder::Check {
                create: format!("CREATE TABLE p ({list}, CHECK ({text}\n))"),
                controlled: format!("CREATE TABLE p ({controlled_list}, CHECK ("),
                before: format!("CREATE TABLE p ({renamed_list}, CHECK ("),
                after: "\n))".to_owned(),
            },
        ),
        // A predicate and a key are the index's, over the table's spare column.
        (
            KeptText::IndexPredicate,
            Holder::Index(format!(
                "CREATE INDEX i ON p ({}) WHERE ({text}\n)",
                quoted(&spare)
            )),
        ),
        (
            KeptText::IndexKey,
            Holder::Index(format!("CREATE INDEX i ON p ((({text}\n)))")),
        ),
    ];
    let holders: Vec<&Holder> = holders
        .iter()
        .filter(|(of, _)| kind.is_none_or(|kind| kind == *of))
        .map(|(_, holder)| holder)
        .collect();
    // One connection for the three, the table made and dropped again for each.
    let Ok(db) = Connection::open_in_memory() else {
        return Hold::CannotSay;
    };
    if !standing {
        // The word is no column of the state: nothing is renamed, and the text
        // binds it to a column of no table. That is the answer where the engine
        // takes the text in the holder (all three, where its kind is unknown).
        let taken = holders.iter().all(|holder| {
            let (table, index) = match holder {
                Holder::Check { create, .. } => (create.clone(), None),
                Holder::Index(create) => (format!("CREATE TABLE p ({list})"), Some(create)),
            };
            let made = db.execute_batch(&table).is_ok()
                && index.is_none_or(|index| db.execute_batch(index).is_ok());
            let _ = db.execute_batch("DROP TABLE IF EXISTS p");
            made
        });
        return if taken {
            Hold::NotHeld
        } else {
            Hold::CannotSay
        };
    }
    let answers: Vec<Hold> = holders
        .iter()
        .filter_map(|holder| {
            let answer = renamed(&db, holder, &list, (&spare, &control), (&asked, &fresh));
            let _ = db.execute_batch("DROP TABLE IF EXISTS p");
            answer
        })
        .collect();
    match answers.split_first() {
        Some((first, rest)) if rest.iter().all(|other| other == first) => *first,
        _ => Hold::CannotSay,
    }
}

/// The first of `moved` that `text` spells and the engine binds to a column
/// before the plan or after it, or cannot say what it binds (DEC-3540.1). A name
/// the text does not spell is not asked, and a string in single quotes is not
/// spelt: nothing the plan does to that name can change what the text means.
pub(crate) fn rebound(
    kind: pbps_dialect::KeptText,
    text: &str,
    before: &[&str],
    after: &[&str],
    moved: &[&str],
) -> Option<pbps_dialect::Rebound> {
    use pbps_dialect::Binds;
    let binds = |hold: Hold| match hold {
        Hold::Held => Binds::Column,
        Hold::NotHeld => Binds::NotColumn,
        Hold::CannotSay => Binds::CannotSay,
    };
    // The text is read once, whatever the number of moved names.
    crate::ordering::may_read_columns(text, moved)
        .into_iter()
        .find_map(|word| {
            let (was, now) = (
                binds(self::binds(kind, text, before, word)),
                binds(self::binds(kind, text, after, word)),
            );
            (was != Binds::NotColumn || now != Binds::NotColumn).then(|| pbps_dialect::Rebound {
                word: word.to_owned(),
                before: was,
                after: now,
            })
        })
}

/// How a text is held on the probe.
enum Holder {
    /// The table's own check: the statement, and what the engine's stored text
    /// holds before and after the text once the column is renamed.
    Check {
        create: String,
        controlled: String,
        before: String,
        after: String,
    },
    /// An index over the spare column, by its statement.
    Index(String),
}

/// What the engine does to the text when `asked` is renamed to `fresh`, beyond
/// what it does to it for any rename: the spare column is renamed first and the
/// stored text read (the baseline, the engine's own output for a rename that
/// binds nothing of the text), then the asked column, and the two are compared.
/// It rewrites exactly the tokens it binds to the column, so a stored text that
/// differs from the baseline is held, whatever the word is spelt like, and one
/// that does not is not. `None` where the holder is refused or a rename is.
fn renamed(
    db: &Connection,
    holder: &Holder,
    list: &str,
    (spare, control): (&str, &str),
    (asked, fresh): (&str, &str),
) -> Option<Hold> {
    let (table, index) = match holder {
        Holder::Check { create, .. } => (create.clone(), None),
        Holder::Index(create) => (format!("CREATE TABLE p ({list})"), Some(create)),
    };
    db.execute_batch(&table).ok()?;
    if let Some(index) = index {
        db.execute_batch(index).ok()?;
    }
    let object = if index.is_some() { "i" } else { "p" };
    let stored = || -> Option<String> {
        let rows = db
            .query(
                &format!("SELECT sql FROM sqlite_schema WHERE name = '{object}'"),
                &[],
            )
            .ok()?;
        Some(rows.first()?.text(0).ok()?.to_owned())
    };
    let rename = |from: &str, to: &str| {
        db.execute_batch(&format!(
            "ALTER TABLE p RENAME COLUMN \"{}\" TO \"{}\"",
            from.replace('"', "\"\""),
            to.replace('"', "\"\"")
        ))
        .ok()
    };
    rename(spare, control)?;
    let baseline = stored()?;
    rename(asked, fresh)?;
    let after = stored()?;
    match holder {
        Holder::Check {
            controlled,
            before,
            after: end,
            ..
        } => {
            let was = baseline
                .strip_prefix(controlled.as_str())?
                .strip_suffix(end.as_str())?;
            let now = after
                .strip_prefix(before.as_str())?
                .strip_suffix(end.as_str())?;
            Some(if now == was {
                Hold::NotHeld
            } else {
                Hold::Held
            })
        }
        Holder::Index(_) => Some(if after == baseline {
            Hold::NotHeld
        } else {
            Hold::Held
        }),
    }
}

#[cfg(test)]
mod tests;
