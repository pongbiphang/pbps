//! A retype written as an edit of the table's stored `CREATE TABLE` text, with
//! no row rewritten (#3485): its statements, what is asked before them, and the
//! switch they need turned off again.

use pbps_db::DbError;
use pbps_db::sqlite::{Connection, Value};
use pbps_dialect::{DialectError, SchemaEditCheck, SchemaEditStep, Statement};
use pbps_model::{StoredRetype, TableName, escape::Escaped};

use crate::emit::{local, qualified, statement};
use crate::validate::invalid;
use crate::{retype, types};

/// The table the edit creates and drops. SQLite keeps a counter of the schema's
/// changes that every connection compares with the one it read the schema at,
/// and writing `sqlite_schema` does not move it; creating a table does.
const SCHEMA_COOKIE: &str = "__pbps_schema_cookie";

/// Why a plan with an edit is refused outside one transaction: its statements
/// leave a switch of the connection on between them.
pub const STAGED_REFUSED: &str =
    "an edit of a table's stored types requires a transactional plan; --staged is unsupported";

/// The statements of one table's edit, in the order they run.
pub(crate) fn statements(
    name: &TableName,
    stored: &str,
    columns: &[StoredRetype],
) -> Result<Vec<Statement>, DialectError> {
    qualified(name)?;
    if columns.is_empty() {
        return Err(invalid(format!(
            "the edit of the stored types of `{}` names no column",
            name.shown()
        )));
    }
    // Derived here and not carried, and each step asked of the one admission:
    // a saved plan cannot ask for an edit the differ would not have planned.
    let mut edited = stored.to_owned();
    for c in columns {
        edited = retype::edited(&edited, c.column.raw(), &c.from, &c.to).ok_or_else(|| {
            invalid(format!(
                "`{}.{}` cannot be retyped from `{}` to `{}` by editing the stored text",
                name.shown(),
                c.column.shown(),
                c.from.shown(),
                c.to.shown()
            ))
        })?;
    }
    let types = columns
        .iter()
        .map(|c| Ok((c.column.clone(), types::normalize(&c.to)?)))
        .collect::<Result<_, DialectError>>()?;
    let cookie = ["main.", &local(SCHEMA_COOKIE)?].concat();
    let write = [
        "UPDATE main.sqlite_schema SET sql = ",
        &literal(&edited),
        " WHERE type = 'table' AND name = ",
        &literal(&name.name),
        " COLLATE NOCASE AND sql = ",
        &literal(stored),
    ]
    .concat();
    let marked = |sql: String, step| {
        let mut statement = statement(sql);
        statement.schema_edit = Some(Box::new(SchemaEditCheck {
            table: name.clone(),
            step,
        }));
        statement
    };
    Ok(vec![
        marked(
            "PRAGMA writable_schema = ON".to_owned(),
            SchemaEditStep::Open,
        ),
        marked(
            write,
            SchemaEditStep::Write {
                stored: stored.to_owned(),
            },
        ),
        // Turns the switch off and reads the schema again.
        statement("PRAGMA writable_schema = RESET".to_owned()),
        statement(["CREATE TABLE ", &cookie, "(x)"].concat()),
        marked(
            ["DROP TABLE ", &cookie].concat(),
            SchemaEditStep::Confirm { edited, types },
        ),
    ])
}

/// `text` as a string literal. Nothing of a stored definition ends one early:
/// SQLite reads a statement's text up to the first NUL, so none holds one.
fn literal(text: &str) -> String {
    ["'", &text.replace('\'', "''"), "'"].concat()
}

/// What must hold before the statement `check` stands before, asked inside the
/// plan's transaction.
pub fn precheck(c: &Connection, check: &SchemaEditCheck) -> Result<(), DbError> {
    let table = &check.table;
    let refused = |why: String| {
        Err(DbError::Refused(format!(
            "the edit of the stored types of `{}`: {why}",
            table.shown()
        )))
    };
    match &check.step {
        SchemaEditStep::Open => {
            let held = c.query(
                "SELECT 1 FROM main.sqlite_schema WHERE type <> 'trigger' AND name = ?1 \
                 COLLATE NOCASE",
                &[Value::Text(SCHEMA_COOKIE.to_owned())],
            )?;
            if !held.is_empty() {
                return refused(format!(
                    "the database holds `{SCHEMA_COOKIE}`, the name of a table the edit creates \
                     and drops; rename or drop it"
                ));
            }
        }
        SchemaEditStep::Write { stored } => {
            // A connection in defensive mode leaves the switch off without a
            // word, and the write would then be refused mid-way.
            if switch(c)? != 1 {
                return refused(
                    "`PRAGMA writable_schema` stayed off on this connection, which is how a \
                     connection in defensive mode answers"
                        .to_owned(),
                );
            }
            if stored_text(c, table)?.as_deref() != Some(stored.as_str()) {
                return refused(
                    "the table's stored text is not the one the plan was made against; plan again"
                        .to_owned(),
                );
            }
        }
        SchemaEditStep::Confirm { edited, types } => {
            if switch(c)? != 0 {
                return refused("`PRAGMA writable_schema` is still on".to_owned());
            }
            if stored_text(c, table)?.as_deref() != Some(edited.as_str()) {
                return refused("the stored text was not written as planned".to_owned());
            }
            let columns = c.query(
                "SELECT name, type FROM pragma_table_xinfo(?1, 'main')",
                &[Value::Text(table.name.clone())],
            )?;
            for (column, to) in types {
                let mut read = None;
                for row in &columns {
                    if row.text(0)?.eq_ignore_ascii_case(column.raw()) {
                        read = types::read_back(row.text(1)?).ok();
                    }
                }
                if read.as_ref() != Some(to) {
                    return refused(format!(
                        "`{}` is not read as `{}` after the edit",
                        column.shown(),
                        to.shown()
                    ));
                }
            }
            // Linear in the table, and the plan's risk says so.
            let found = c.query(
                &["PRAGMA main.quick_check(", &literal(&table.name), ")"].concat(),
                &[],
            )?;
            let said: Vec<&str> = found
                .iter()
                .map(|row| row.text(0))
                .collect::<Result<_, _>>()?;
            if said != ["ok"] {
                return refused(format!(
                    "`PRAGMA quick_check` answers: {}",
                    Escaped(&said.join("; "))
                ));
            }
        }
    }
    Ok(())
}

/// Turns the switch off where an edit may have left it on: a rollback does not.
pub fn reset(c: &Connection) -> Result<(), DbError> {
    c.execute_batch("PRAGMA writable_schema = RESET")
}

fn switch(c: &Connection) -> Result<i64, DbError> {
    let read = c.query("PRAGMA writable_schema", &[])?;
    read.first()
        .ok_or_else(|| DbError::Refused("`PRAGMA writable_schema` answered nothing".to_owned()))?
        .integer(0)
}

fn stored_text(c: &Connection, table: &TableName) -> Result<Option<String>, DbError> {
    let rows = c.query(
        "SELECT sql FROM main.sqlite_schema WHERE type = 'table' AND name = ?1 COLLATE NOCASE",
        &[Value::Text(table.name.clone())],
    )?;
    rows.first()
        .map(|row| Ok(row.text(0)?.to_owned()))
        .transpose()
}

#[cfg(test)]
mod tests;
