//! Checks before a plan runs (item 6 of #2950, DEC-2950.15).
//!
//! What the other engines ask before an apply's first statement is mostly about
//! a server: roles, editions, session settings, a catalog another connection
//! can change. None of that exists here. What is left is small and real, and is
//! asked of the connection and the file, never of the rows (the data probes are
//! not built, DEC-2950.15):
//!
//! - **the connection's own settings** that decide what the plan's statements
//!   mean ([`connection_problems`]);
//! - **the library against the plan** ([`library_problems`]);
//! - **the ledger** (`state::ledger_problems`, item 5d), asked again here so a
//!   caller has one answer;
//! - **what a run on this library does not prove** when the project's floor is
//!   older ([`floor_notes`]), a note and not a refusal.
//!
//! Every function is a read: whether the file can be written is learned from the
//! first write, the lock's (DEC-3502.6). An answer that cannot be read is an
//! error and never an empty list.

use pbps_db::DbError;
use pbps_db::sqlite::Connection;
use pbps_model::ChangeSet;

use crate::emit::Form;
use crate::state;
use crate::{Version, catalog};

/// What the checks found: `problems` refuse, one line each, and `notes` are
/// printed and refuse nothing.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Verdict {
    pub problems: Vec<String>,
    pub notes: Vec<String>,
}

/// One numeric connection setting the plan's statements depend on, the value it must
/// have, and what goes wrong otherwise (each measured on the bundled library).
struct Setting {
    pragma: &'static str,
    wanted: i64,
    why: &'static str,
}

/// The defaults of the bundled library are the `wanted` values, and `foreign_keys`
/// is on because the library is built with it. The connection is this tool's own,
/// so nothing outside the process changes these: the read is the guard for a
/// wiring that sets one, and for a library that is not the bundled one, as the
/// connection module's own read-back of `foreign_keys` is.
const SETTINGS: [Setting; 6] = [
    Setting {
        pragma: "foreign_keys",
        wanted: 1,
        why: "the ledger and the plan's constraints rely on it",
    },
    Setting {
        pragma: "legacy_alter_table",
        wanted: 0,
        why: "a rename would leave a view and a trigger naming the old name, and every statement \
              would still succeed",
    },
    Setting {
        pragma: "ignore_check_constraints",
        wanted: 0,
        why: "a CHECK would not be enforced on writes, and the ledger's widths rest on CHECKs",
    },
    Setting {
        pragma: "defer_foreign_keys",
        wanted: 0,
        why: "a violation would fail at the commit, not at its statement",
    },
    Setting {
        pragma: "query_only",
        wanted: 0,
        why: "every write would be refused",
    },
    Setting {
        pragma: "writable_schema",
        wanted: 0,
        why: "a statement could edit the catalog",
    },
];

/// How the connection differs from the one the plan's statements are written
/// for, one line each; empty when it does not.
pub fn connection_problems(c: &Connection) -> Result<Vec<String>, DbError> {
    let mut found = Vec::new();
    for setting in &SETTINGS {
        let rows = c.query(&format!("PRAGMA {}", setting.pragma), &[])?;
        let Some(row) = rows.first() else {
            return Err(DbError::BadRow(format!(
                "`PRAGMA {}` returned no row",
                setting.pragma
            )));
        };
        let value = row.integer(0)?;
        if value != setting.wanted {
            found.push(format!(
                "`PRAGMA {}` reads {value} on this connection and this tool needs {}: {}",
                setting.pragma, setting.wanted, setting.why
            ));
        }
    }
    found.extend(journal_off(c)?);
    Ok(found)
}

/// The line for a connection whose rollback journal is off, if it is.
///
/// SQLite documents a rollback as undefined with `journal_mode = OFF`. Measured:
/// a small rolled-back transaction is dropped from the page cache, and one large
/// enough to have written pages reports success and leaves them in the file. So
/// a failed apply could keep part of what ran.
fn journal_off(c: &Connection) -> Result<Option<String>, DbError> {
    let rows = c.query("PRAGMA journal_mode", &[])?;
    let Some(row) = rows.first() else {
        return Err(DbError::BadRow(
            "`PRAGMA journal_mode` returned no row".into(),
        ));
    };
    Ok(row.text(0)?.eq_ignore_ascii_case("off").then(|| {
        "`PRAGMA journal_mode` reads off on this connection and this tool needs a journal: \
         without one a rollback is not reliable, so a failed apply could keep part of what ran"
            .to_owned()
    }))
}

/// What the library's version cannot do that the plan or the reader needs, one
/// line each.
///
/// The floor gates only text kept in the file (DEC-2950.4), because the in-place
/// forms are run by the library that is linked. That is what makes this check
/// unable to fail with the bundled library; it is the guard that decision says
/// comes back if statements are ever run on another one.
pub fn library_problems(c: &Connection, changes: &ChangeSet) -> Result<Vec<String>, DbError> {
    Ok(library_lines(c.version()?, changes))
}

fn library_lines(library: Version, changes: &ChangeSet) -> Vec<String> {
    let mut found = Vec::new();
    if library < catalog::NEEDED {
        found.push(format!(
            "reading a SQLite catalog needs {} (`PRAGMA table_list`), and this library is {library}",
            catalog::NEEDED
        ));
    }
    let mut seen: Vec<Form> = Vec::new();
    for planned in &changes.changes {
        let Some(form) = Form::of(&planned.change) else {
            continue;
        };
        if seen.contains(&form) {
            continue;
        }
        seen.push(form);
        if library < form.arrival() {
            found.push(format!(
                "{} needs SQLite {}, and this library is {library}",
                form.words(),
                form.arrival()
            ));
        }
    }
    found
}

/// What a run on this library does not prove when the project's floor is older.
///
/// The floor gates only text this tool writes into the file, and of that only
/// `TRUE` and `FALSE` (DEC-2950.4, #2965). A declared default, check, index
/// filter or view body can keep syntax newer than the floor, and a library at the
/// floor cannot open the file then. Nothing run here on the newer library can
/// show it.
pub fn floor_notes(library: Version, floor: Version) -> Vec<String> {
    if floor >= library {
        return Vec::new();
    }
    vec![format!(
        "this run uses SQLite {library} and the project's floor is {floor}: text this tool \
         writes into the file is checked against the floor only for TRUE and FALSE, so a \
         declared default, check, index filter or view body can keep syntax newer than \
         {floor} (`DEFAULT (1_000)` needs 3.46), which a library at the floor cannot open"
    )]
}

/// What a plan is checked against before it runs: the connection, the library,
/// the ledger and the floor note.
pub fn before_apply(
    c: &Connection,
    changes: &ChangeSet,
    floor: Version,
) -> Result<Verdict, DbError> {
    verdict_for(c, c.version()?, changes, floor)
}

/// [`before_apply`] with the library's version given, so a test can ask what an
/// older library would be told.
fn verdict_for(
    c: &Connection,
    library: Version,
    changes: &ChangeSet,
    floor: Version,
) -> Result<Verdict, DbError> {
    let mut verdict = Verdict::default();
    verdict.problems.extend(connection_problems(c)?);
    verdict.problems.extend(library_lines(library, changes));
    verdict.problems.extend(state::ledger_problems(c)?);
    verdict.notes.extend(floor_notes(library, floor));
    Ok(verdict)
}

/// The refusal an apply gives when [`before_apply`] found problems.
#[must_use]
pub fn refusal(problems: &[String]) -> String {
    format!(
        "{}.\nNothing was changed. Fix what is named, or run against a database where it \
         does not apply, and run again.",
        problems.join(";\n")
    )
}

#[cfg(test)]
mod tests;
