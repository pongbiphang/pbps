//! The catalog reader (item 4 of #2950): `sqlite_schema` and the catalog
//! pragmas for structure, then a tokenizer for what exists only in the stored
//! `CREATE` text (CHECK, partial index predicates, constraint names, view
//! bodies, triggers). Text it does not fully recognise is refused, never
//! compared.
//!
//! The same shape as the other engines' readers: [`read_raw`] runs the queries
//! and decides nothing, [`assemble`] is pure and decides everything, and
//! [`introspect`] reads inside one read transaction and returns the
//! [`Pulled`] every connected command consumes. It is synchronous on the
//! crate's own connection; the wiring runs it on a blocking thread.
//!
//! Only `main` is read. SQLite's own tables (`sqlite_*`), the ledger's, the
//! shadow tables of a virtual table and the connection's `temp` and attached
//! databases are not the file's schema. A NULL is read as absent and a value of
//! another type as an error, and an object the catalog lists but cannot be
//! read is an error: an unreadable or hidden object never reads as nothing
//! there. A view's columns are never read (`PRAGMA table_xinfo` of a view that
//! names what is gone fails, and a rollback after it can leave the schema
//! cache unreliable).
//!
//! The pragmas are asked as statements ([`crate::pragma`], DEC-2994.1): a table
//! or view named like a pragma's table-valued function answers in the function's
//! place, and nothing answers in a statement's, so such a database is read like
//! any other, those objects included.

use std::collections::{BTreeMap, BTreeSet};

use pbps_db::DbError;
use pbps_db::catalog::Pulled;
use pbps_db::sqlite::{Connection, Version};
use pbps_model::escape::Escaped;
use pbps_model::{Module, ModuleId};

mod assemble;
pub(crate) mod facts;
pub mod inventory;
#[cfg(test)]
mod tests;
pub(crate) mod text;

pub(crate) use assemble::{assemble, assemble_with_left_out, joined};
use facts::Facts;

use crate::pragma::{self, database_list, table_list};
use crate::{READ, ident, names};

/// The first release with `PRAGMA table_list`, which the reader needs.
pub(crate) const NEEDED: Version = Version::new(3, 37, 0);

/// A table and everything the pragmas say about it.
pub(crate) struct RawTable {
    pub name: String,
    pub sql: String,
    pub facts: Facts,
}

/// An index made with `CREATE INDEX`, by the table it is on.
pub(crate) struct RawIndex {
    pub name: String,
    pub table: String,
    pub sql: String,
}

pub(crate) struct RawView {
    pub name: String,
    pub sql: String,
}

pub(crate) struct RawTrigger {
    pub name: String,
    /// The `tbl_name` of the catalog: the table or view, as the statement
    /// spelt it.
    pub table: String,
    pub sql: String,
}

/// Everything one read found, with no decision made.
#[derive(Default)]
pub(crate) struct RawCatalog {
    pub tables: Vec<RawTable>,
    pub virtuals: Vec<String>,
    pub indexes: Vec<RawIndex>,
    pub views: Vec<RawView>,
    pub triggers: Vec<RawTrigger>,
    /// Tables named like the middle step of a case-only rename.
    pub intermediates: Vec<String>,
    pub attached: Vec<String>,
    /// What the connection holds outside `main`: `(schema, kind, name)`, for the
    /// attached databases' tables and views and for the `temp` schema's objects.
    pub elsewhere: Vec<(String, String, String)>,
}

fn unreadable(what: &str, name: &str) -> DbError {
    DbError::BadRow(format!(
        "{what} `{}` is listed by the catalog and has no stored text to read",
        Escaped(name)
    ))
}

/// How much of the catalog a read asks for.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Scope {
    Whole,
    /// What the modules are made of: the views, the triggers, and the tables a
    /// trigger is on, because whether such a table is read decides whether its
    /// trigger is, and under what spelling. No other table is asked about.
    Modules,
}

/// Runs the queries. Sorted by name, whatever order the engine answers in.
pub(crate) fn read_raw(c: &Connection) -> Result<RawCatalog, DbError> {
    read_scoped(c, Scope::Whole)
}

/// [`read_raw`], of as much as `scope` asks.
pub(crate) fn read_scoped(c: &Connection, scope: Scope) -> Result<RawCatalog, DbError> {
    let version = c.version()?;
    if version < NEEDED {
        return Err(DbError::Refused(format!(
            "reading a SQLite catalog needs {NEEDED} or later (`PRAGMA table_list`); this library is {version}"
        )));
    }
    let mut raw = RawCatalog::default();
    // The stored text of every object, by kind and name. A NULL is an object
    // with no text (an automatic index); it is kept apart from an empty one.
    let mut stored: Vec<(String, String, String, Option<String>)> = Vec::new();
    for r in c.query(
        "SELECT type, name, tbl_name, sql IS NULL, COALESCE(sql, '') FROM sqlite_schema ORDER BY type, name",
        &[],
    )? {
        let sql = (r.integer(3)? == 0).then(|| r.text(4).map(str::to_owned)).transpose()?;
        stored.push((r.text(0)?.to_owned(), r.text(1)?.to_owned(), r.text(2)?.to_owned(), sql));
    }
    // Indexed once, so that an object's text is not searched for through every
    // row; of two rows of one kind and name, the first.
    let mut texts = BTreeMap::new();
    for (kind, name, _, sql) in &stored {
        texts.entry((kind.as_str(), name.as_str())).or_insert(sql);
    }
    let text_of = |kind: &str, name: &str| texts.get(&(kind, name)).and_then(|sql| (*sql).clone());
    // What some trigger is on, folded as SQLite compares names, for a modules
    // read to ask each table of. Gathered once: a search of the stored rows for
    // each table would cost the square of the schema.
    let triggered: BTreeSet<_> = stored
        .iter()
        .filter(|(kind, ..)| scope == Scope::Modules && kind == "trigger")
        .map(|(_, _, on, _)| ident::fold(on))
        .collect();
    // A set, since every row of the schema table is looked up in it.
    let mut listed: BTreeSet<String> = BTreeSet::new();
    for r in pragma::by_name(pragma::tables(c)?, table_list::NAME)? {
        let (name, kind) = (
            r.text(table_list::NAME)?.to_owned(),
            r.text(table_list::KIND)?.to_owned(),
        );
        listed.insert(name.clone());
        // `sqlite_*` is SQLite's, and a shadow table belongs to its virtual one.
        // Only a table can be the ledger's: a view under one of its names is
        // the file's own, and is said so by the assembly.
        if ident::has_reserved_prefix(&name)
            || kind == "shadow"
            || (kind == "table" && names::is_ledger(&name))
        {
            continue;
        }
        match kind.as_str() {
            "table" if names::is_intermediate(&name) => raw.intermediates.push(name),
            "table"
                if scope == Scope::Modules && !triggered.contains(ident::fold(&name).as_ref()) => {}
            "table" => {
                let sql = text_of("table", &name).ok_or_else(|| unreadable("table", &name))?;
                // Listed a moment ago in this snapshot and not there now cannot
                // be told from a table with no columns, so it is an error.
                let Some(facts) = facts::read(c, &name)? else {
                    return Err(DbError::BadRow(format!(
                        "the table `{}` is listed by the catalog and then not found",
                        Escaped(&name)
                    )));
                };
                raw.tables.push(RawTable { name, sql, facts });
            }
            "virtual" => raw.virtuals.push(name),
            "view" => {
                let sql = text_of("view", &name).ok_or_else(|| unreadable("view", &name))?;
                raw.views.push(RawView { name, sql });
            }
            other => {
                return Err(DbError::BadRow(format!(
                    "`{}` is listed with the kind `{}`, which this reader does not know",
                    Escaped(&name),
                    Escaped(other)
                )));
            }
        }
    }
    for (kind, name, table, sql) in &stored {
        match kind.as_str() {
            "table" | "view" if !ident::has_reserved_prefix(name) && !listed.contains(name) => {
                return Err(DbError::BadRow(format!(
                    "`{}` is in the schema table and is not listed as a table or a view",
                    Escaped(name)
                )));
            }
            "index" if !ident::has_reserved_prefix(table) && !names::is_ledger(table) => {
                if let Some(sql) = sql {
                    raw.indexes.push(RawIndex {
                        name: name.clone(),
                        table: table.clone(),
                        sql: sql.clone(),
                    });
                }
            }
            "trigger" => raw.triggers.push(RawTrigger {
                name: name.clone(),
                table: table.clone(),
                sql: sql.clone().ok_or_else(|| unreadable("trigger", name))?,
            }),
            _ => {}
        }
    }
    // What is left only warns of what is outside `main`.
    if scope == Scope::Modules {
        return Ok(raw);
    }
    for r in pragma::by_name(pragma::databases(c)?, database_list::NAME)? {
        let name = r.text(database_list::NAME)?;
        if name != "main" && name != "temp" {
            raw.attached.push(name.to_owned());
        }
    }
    // Not the file's schema, and said by name rather than left unsaid. Indexes
    // and triggers are listed for `temp` only: `PRAGMA table_list` has none, and
    // an attached database's would need a catalog query per database.
    let everywhere = pragma::sorted(pragma::tables_everywhere(c)?, |r| {
        Ok((
            r.text(table_list::SCHEMA)?.to_owned(),
            r.text(table_list::NAME)?.to_owned(),
        ))
    })?;
    for r in &everywhere {
        let (schema, kind, name) = (
            r.text(table_list::SCHEMA)?,
            r.text(table_list::KIND)?,
            r.text(table_list::NAME)?,
        );
        if schema != "main" && kind != "shadow" && !ident::has_reserved_prefix(name) {
            raw.elsewhere
                .push((schema.to_owned(), kind.to_owned(), name.to_owned()));
        }
    }
    for r in c.query(
        "SELECT type, name FROM sqlite_temp_schema WHERE type IN ('index', 'trigger') AND sql IS NOT NULL ORDER BY type, name",
        &[],
    )? {
        raw.elsewhere
            .push(("temp".to_owned(), r.text(0)?.to_owned(), r.text(1)?.to_owned()));
    }
    Ok(raw)
}

/// Reads the schema inside a transaction the caller has open (the closing read
/// of an apply), so the read and what the apply wrote are one snapshot.
pub fn introspect_within_transaction(c: &Connection) -> Result<Pulled, DbError> {
    if !c.in_transaction() {
        return Err(DbError::Refused(
            "a catalog read inside a transaction was asked for outside one".into(),
        ));
    }
    Ok(assemble(&read_raw(c)?))
}

/// Reads the schema in one read transaction: the catalog queries see one
/// snapshot, and the read takes no write lock.
pub fn introspect(c: &mut Connection) -> Result<Pulled, DbError> {
    c.transaction(&READ, |tx| Ok(assemble(&read_raw(tx)?)))
}

/// The modules [`introspect`] reads, equal to its own, without asking about a
/// table no trigger is on. For a caller that compares modules only and should not
/// pay for the tables (DEC-3165.1).
///
/// The same [`assemble`] decides, over less. That is enough because a view is
/// decided from its own text, a trigger from its own text and from whether what
/// it is on was read, and whether a table is read from that table alone. What a
/// table holds can depend on other tables; no module asks.
pub fn modules(c: &mut Connection) -> Result<BTreeMap<ModuleId, Module>, DbError> {
    c.transaction(&READ, |tx| {
        Ok(assemble(&read_scoped(tx, Scope::Modules)?).schema.modules)
    })
}
