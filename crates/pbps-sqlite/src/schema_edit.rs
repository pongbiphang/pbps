//! A retype written as an edit of the table's stored `CREATE TABLE` text, with
//! no row rewritten (#3485): its statements, what is asked before them, and the
//! switch they need turned off again.

use std::collections::{BTreeMap, BTreeSet};

use pbps_db::DbError;
use pbps_db::sqlite::{Connection, Value};
use pbps_dialect::{DialectError, EditedText, SchemaEditCheck, Statement};
use pbps_model::{Change, StoredRetype, TableChange, TableName, escape::Escaped};

use crate::emit::{local, qualified, statement};
use crate::pragma::table_xinfo;
use crate::validate::invalid;
use crate::{pragma, retype, types};

/// The view the edit creates and drops: that moves SQLite's count of schema
/// changes, which writing `sqlite_schema` does not. Dropping a table would also
/// delete the statistics held under its name.
const SCHEMA_COOKIE: &str = "__pbps_schema_cookie";

/// Why a plan with an edit is refused outside one transaction: its statements
/// leave a switch of the connection on between them.
pub const STAGED_REFUSED: &str =
    "an edit of a table's stored types requires a transactional plan; --staged is unsupported";

/// One table's part of an edit, as its change states it.
pub(crate) struct Edit<'a> {
    pub name: &'a TableName,
    pub stored: &'a str,
    pub columns: &'a [StoredRetype],
}

impl<'a> Edit<'a> {
    pub(crate) fn of(change: &'a Change) -> Option<Self> {
        let Change::Table(TableChange::EditStoredTypes {
            name,
            stored,
            columns,
            ..
        }) = change
        else {
            return None;
        };
        Some(Self {
            name,
            stored,
            columns,
        })
    }
}

/// The statements of one edit of stored texts, in the order they run: the same
/// five for one table as for many. Each reset of the switch makes the
/// connection read the whole schema again, so the texts are written together
/// and the schema is read again once.
pub(crate) fn statements(edits: &[Edit<'_>]) -> Result<Vec<Statement>, DialectError> {
    let mut named = BTreeSet::new();
    let (mut rows, mut stored_texts, mut edited_texts) = (Vec::new(), Vec::new(), Vec::new());
    for Edit {
        name,
        stored,
        columns,
    } in edits
    {
        qualified(name)?;
        if columns.is_empty() {
            return Err(invalid(format!(
                "the edit of the stored types of `{}` names no column",
                name.shown()
            )));
        }
        // The joined `UPDATE` would take one of two rows for a table, unsaid.
        if !named.insert(name.name.to_ascii_lowercase()) {
            return Err(invalid(format!(
                "the plan edits the stored types of `{}` twice",
                name.shown()
            )));
        }
        // Derived here and not carried, and asked of the one admission: a saved
        // plan cannot ask for an edit the differ would not have planned.
        let edited = retype::edited(stored, columns).ok_or_else(|| {
            let asked: Vec<_> = columns
                .iter()
                .map(|c| {
                    format!(
                        "`{}` from `{}` to `{}`",
                        c.column.shown(),
                        c.from.shown(),
                        c.to.shown()
                    )
                })
                .collect();
            invalid(format!(
                "the stored text of `{}` cannot be edited to retype {}",
                name.shown(),
                asked.join(", ")
            ))
        })?;
        let row = [literal(&name.name), literal(stored), literal(&edited)].join(", ");
        rows.push(["(", &row, ")"].concat());
        stored_texts.push(((*name).clone(), (*stored).to_owned()));
        edited_texts.push(EditedText {
            table: (*name).clone(),
            text: edited,
            types: columns
                .iter()
                .map(|c| Ok((c.column.clone(), types::normalize(&c.to)?)))
                .collect::<Result<_, DialectError>>()?,
        });
    }
    let cookie = ["main.", &local(SCHEMA_COOKIE)?].concat();
    // One statement for every table: `sqlite_schema` has no index, so one a
    // table would each read all of it. SQLite indexes the join for this one.
    let write = [
        "UPDATE main.sqlite_schema SET sql = planned.column3 FROM (VALUES\n",
        &rows.join(",\n"),
        "\n) AS planned WHERE sqlite_schema.type = 'table' AND sqlite_schema.name = planned.column1 \
         COLLATE NOCASE AND sqlite_schema.sql = planned.column2",
    ]
    .concat();
    let marked = |sql: String, check| {
        let mut statement = statement(sql);
        statement.schema_edit = Some(Box::new(check));
        statement
    };
    Ok(vec![
        marked(
            "PRAGMA writable_schema = ON".to_owned(),
            SchemaEditCheck::Open,
        ),
        marked(write, SchemaEditCheck::Write(stored_texts)),
        // Turns the switch off and reads the schema again.
        statement("PRAGMA writable_schema = RESET".to_owned()),
        statement(["CREATE VIEW ", &cookie, " AS SELECT 1"].concat()),
        marked(
            ["DROP VIEW ", &cookie].concat(),
            SchemaEditCheck::Confirm(edited_texts),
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
    let refused = |why: String| {
        Err(DbError::Refused(format!(
            "the edit of the stored types: {why}"
        )))
    };
    let of = |table: &TableName, why: String| {
        Err(DbError::Refused(format!(
            "the edit of the stored types of `{}`: {why}",
            table.shown()
        )))
    };
    match check {
        SchemaEditCheck::Open => {
            let held = c.query(
                "SELECT 1 FROM main.sqlite_schema WHERE type <> 'trigger' AND name = ?1 \
                 COLLATE NOCASE",
                &[Value::Text(SCHEMA_COOKIE.to_owned())],
            )?;
            if !held.is_empty() {
                // A trigger of that name stands beside the view: SQLite keeps
                // trigger names apart.
                return refused(format!(
                    "the database holds a table, view or index named `{SCHEMA_COOKIE}`, which \
                     the edit creates and drops; rename or drop it"
                ));
            }
        }
        SchemaEditCheck::Write(tables) => {
            // A connection in defensive mode leaves the switch off without a
            // word, and the write would then be refused mid-way.
            if switch(c)? != 1 {
                return refused(
                    "`PRAGMA writable_schema` stayed off on this connection, which is how a \
                     connection in defensive mode answers"
                        .to_owned(),
                );
            }
            let held = texts(c)?;
            for (table, stored) in tables {
                if held.get(&table.name.to_ascii_lowercase()) != Some(stored) {
                    return of(
                        table,
                        "the table's stored text is not the one the plan was made against; plan \
                         again"
                            .to_owned(),
                    );
                }
            }
        }
        SchemaEditCheck::Confirm(tables) => {
            if switch(c)? != 0 {
                return refused("`PRAGMA writable_schema` is still on".to_owned());
            }
            let held = texts(c)?;
            for EditedText { table, text, types } in tables {
                if held.get(&table.name.to_ascii_lowercase()) != Some(text) {
                    return of(
                        table,
                        "the stored text was not written as planned".to_owned(),
                    );
                }
                // The statements, not the table-valued functions, which an
                // object of the database can shadow (DEC-2994.1). One reading
                // for all columns.
                let mut declared = BTreeMap::new();
                for row in pragma::columns(c, &table.name)? {
                    declared.insert(
                        row.text(table_xinfo::NAME)?.to_ascii_lowercase(),
                        row.text(table_xinfo::TYPE)?.to_owned(),
                    );
                }
                for (column, to) in types {
                    let read = declared
                        .get(&column.raw().to_ascii_lowercase())
                        .and_then(|ty| types::read_back(ty).ok());
                    if read.as_ref() != Some(to) {
                        return of(
                            table,
                            format!(
                                "`{}` is not read as `{}` after the edit",
                                column.shown(),
                                to.shown()
                            ),
                        );
                    }
                }
                // Linear in the table, and the plan's risk says so.
                let found = pragma::quick_check(c, &table.name)?;
                let said: Vec<&str> = found
                    .iter()
                    .map(|row| row.text(0))
                    .collect::<Result<_, _>>()?;
                if said != ["ok"] {
                    return of(
                        table,
                        format!(
                            "`PRAGMA quick_check` answers: {}",
                            Escaped(&said.join("; "))
                        ),
                    );
                }
            }
        }
    }
    Ok(())
}

/// Turns the switch off where an edit may have left it on, which a rollback does
/// not, and drops the schema as read. After a rollback alone a connection can
/// still answer the edited text, so this follows one.
pub fn reset(c: &Connection) -> Result<(), DbError> {
    c.execute_batch("PRAGMA writable_schema = RESET")
}

fn switch(c: &Connection) -> Result<i64, DbError> {
    let read = c.query("PRAGMA writable_schema", &[])?;
    read.first()
        .ok_or_else(|| DbError::Refused("`PRAGMA writable_schema` answered nothing".to_owned()))?
        .integer(0)
}

/// Every table's stored text by its name as SQLite compares it, from one
/// reading: a look at `sqlite_schema` a table would read all of it each time.
fn texts(c: &Connection) -> Result<BTreeMap<String, String>, DbError> {
    let rows = c.query(
        "SELECT name, sql FROM main.sqlite_schema WHERE type = 'table'",
        &[],
    )?;
    rows.iter()
        .map(|row| Ok((row.text(0)?.to_ascii_lowercase(), row.text(1)?.to_owned())))
        .collect()
}

#[cfg(test)]
mod tests;
