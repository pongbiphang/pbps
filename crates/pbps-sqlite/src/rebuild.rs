//! What the table rebuild asks of a database (item 8 of #2950), when the plan
//! is made and again before it runs.
//!
//! [`precheck`] is what runs before a rebuild's first statement. [`baseline`]
//! reads what a rebuild keeps that the model does not hold, the order of the
//! table's parts and whether it has statistics, for whoever makes the plan; the
//! precheck reads it again, since the drift checksum sees neither
//! (DEC-3291.1). Between tables there is nothing a rebuild writes back: where
//! the order two child tables were made in can show, it refuses to change it
//! (DEC-3291.3).
//!
//! A rebuild writes the table again from the model, so whatever the stored text
//! holds that the model does not would be gone, with no error. [`unrestatable`]
//! names it, so that a caller can refuse the rebuild by name instead.
//!
//! **The list holds the reasons known by name. It is not a proof that the
//! stored text can be written back**: an empty list says that none of them was
//! found. The proof, comparing what the rebuild would write with the stored
//! text, belongs with the code that writes it.

use std::cell::OnceCell;
use std::collections::{BTreeMap, HashMap, HashSet};

use pbps_db::DbError;
use pbps_db::sqlite::{Connection, Record, Value};
use pbps_dialect::{NewKey, RebuildCheck, RebuildSequence};
use pbps_model::escape::Escaped;
use pbps_model::{
    ColumnName, ForeignKey, ReferentialAction, Restated, StoredKey, StoredLayout, Table, TableName,
};

use crate::catalog::facts::Facts;
use crate::catalog::inventory::{self, ForeignKeyEntry};
use crate::catalog::text::{self, Kind, Marker, Place, TableText, Target};
use crate::catalog::{
    Assembled, RawCatalog, RawTable, assemble_with_left_out, joined, read_raw, read_scoped,
    scope_of,
};
use crate::emit::table::action;
use crate::layout::matched;
use crate::lexis;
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
    let assembled = assemble_with_left_out(&raw);
    let stored = raw.tables.iter().find(|t| ident::same(&t.name, table));
    unrestatable_in(
        c,
        &raw,
        &assembled,
        assembled.left_out.iter(),
        stored,
        table,
    )
}

/// [`unrestatable`] from a catalog that is already read, `stored` being the
/// table it holds under that name and `left_out` what the model does not hold,
/// of this table at least.
fn unrestatable_in<'a>(
    c: &Connection,
    raw: &RawCatalog,
    assembled: &Assembled,
    left_out: impl Iterator<Item = &'a (String, Unrestatable)>,
    stored: Option<&RawTable>,
    table: &str,
) -> Result<Option<Vec<Unrestatable>>, DbError> {
    let Some(name) = stored.map(|t| t.name.as_str()).or_else(|| {
        raw.virtuals
            .iter()
            .chain(&raw.intermediates)
            .map(String::as_str)
            .find(|name| ident::same(name, table))
    }) else {
        return unread(c, table);
    };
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
            .filter(|(of, _)| ident::same(of, name))
            .map(|(_, lost)| lost.clone()),
    );
    if let Some(stored) = stored
        && let Some(read) = assembled
            .pulled
            .schema
            .tables
            .get(&TableName::new("main", &stored.name))
    {
        found.extend(rowid_moved(&stored.facts, read));
    }
    Ok(Some(found))
}

/// What a rebuild keeps of a table that the model does not hold.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RebuildBaseline {
    /// The order the database holds the table's parts in.
    pub layout: StoredLayout,
    /// `sqlite_stat1` holds rows under the name asked, and no table the plan
    /// drops takes them first.
    pub statistics: bool,
    /// How many tables of `main` were made before this one: its place in
    /// `sqlite_schema`. A rebuild makes its table the newest, so rebuilding in
    /// this order leaves the tables' order as it was (DEC-3291.3, DEC-3291.5).
    pub age: u64,
    /// The stored `CREATE TABLE` text (#3485).
    pub text: Option<String>,
    /// The table's triggers, as stored, in the order a rebuild writes them
    /// again (DEC-2950.44).
    pub restated: Vec<Restated>,
}

/// What a plan's rebuild of the table `table` of `main` is made from, beside
/// the model: `None` where `main` has no such table, and an error where it
/// cannot be read, which is neither a table with no parts nor one with no
/// statistics.
///
/// `runs_as` is the name the table has when the rebuild runs, spelt as SQLite
/// stores it then: after a rename of the same plan, the new one. Statistics are
/// asked under that name, the way [`precheck`] asks (DEC-3291.4). This asks
/// for a plan that drops no table ([`baselines`]).
///
/// The catalog is read in several statements, so the caller holds a read
/// transaction.
pub fn baseline(
    c: &Connection,
    table: &str,
    runs_as: &str,
) -> Result<Option<RebuildBaseline>, DbError> {
    Ok(baselines(c, &[(table, runs_as)])?.remove(0))
}

/// [`baseline`] of several tables from one reading of the catalog, in the order
/// asked: each is `(table, runs_as)`. What a plan reads for every table it
/// rebuilds costs one pass over the catalog, not one for each.
pub fn baselines(
    c: &Connection,
    asked: &[(&str, &str)],
) -> Result<Vec<Option<RebuildBaseline>>, DbError> {
    let snapshot = Snapshot::read(c)?;
    asked
        .iter()
        .map(|(table, runs_as)| snapshot.baseline(c, table, runs_as))
        .collect()
}

/// One reading of the catalog, which every question a plan asks of the tables it
/// rebuilds is answered from: N tables cost one reading, and only what is asked
/// of one table's rows and indexes is read again for it.
///
/// The catalog is read in several statements, so the caller holds a read
/// transaction from [`Snapshot::read`] to its last question.
pub struct Snapshot {
    raw: RawCatalog,
    assembled: Assembled,
    /// A table's name, ASCII case folded as SQLite compares it, to its place in
    /// `raw.tables`.
    tables: HashMap<String, usize>,
    /// The same, to how many tables were made before it.
    ages: HashMap<String, u64>,
    /// The same, to the places in `assembled.left_out` of what the model does
    /// not hold of the table.
    left_out: HashMap<String, Vec<usize>>,
    /// The same, to the table's triggers as `sqlite_schema` stores them, oldest
    /// first. The catalog reader lists them by name and this is the order they
    /// fire in, so they are read here, once for the plan (DEC-2950.44).
    triggers: HashMap<String, Vec<Restated>>,
    /// The names `sqlite_stat1` holds rows under, as written. Read when first
    /// asked: it has no index to ask one name of.
    statistics: OnceCell<HashSet<String>>,
}

impl Snapshot {
    pub fn read(c: &Connection) -> Result<Self, DbError> {
        let raw = read_raw(c)?;
        let assembled = assemble_with_left_out(&raw);
        let tables = raw
            .tables
            .iter()
            .enumerate()
            .map(|(at, table)| (table.name.to_ascii_lowercase(), at))
            .collect();
        let made = c.query(
            "SELECT name FROM main.sqlite_schema WHERE type = 'table' ORDER BY rowid",
            &[],
        )?;
        let ages = made
            .iter()
            .zip(0..)
            .map(|(row, age)| Ok((row.text(0)?.to_ascii_lowercase(), age)))
            .collect::<Result<_, DbError>>()?;
        let left_out = places(assembled.left_out.iter().map(|(of, _)| of.as_str()));
        #[cfg(test)]
        tests::TRIGGER_READS.with(|count| count.set(count.get() + 1));
        let mut triggers: HashMap<String, Vec<Restated>> = HashMap::new();
        for row in c.query(
            "SELECT tbl_name, name, sql FROM main.sqlite_schema WHERE type = 'trigger' \
             ORDER BY rowid",
            &[],
        )? {
            triggers
                .entry(row.text(0)?.to_ascii_lowercase())
                .or_default()
                .push(restated_row(&row, 1, 2)?);
        }
        Ok(Self {
            raw,
            assembled,
            tables,
            ages,
            left_out,
            triggers,
            statistics: OnceCell::new(),
        })
    }

    fn stored(&self, table: &str) -> Option<&RawTable> {
        let at = self.tables.get(&table.to_ascii_lowercase())?;
        self.raw.tables.get(*at)
    }

    /// The stored `CREATE TABLE` of `table`, where `main` holds it.
    pub fn text(&self, table: &str) -> Option<&str> {
        self.stored(table).map(|table| table.sql.as_str())
    }

    /// [`baseline`] of one table.
    pub fn baseline(
        &self,
        c: &Connection,
        table: &str,
        runs_as: &str,
    ) -> Result<Option<RebuildBaseline>, DbError> {
        let stored = self.stored(table);
        let Some((name, layout)) = layout_in(c, &self.raw, &self.assembled, stored, table)? else {
            return Ok(None);
        };
        // The table was read as a table of `main`, so `sqlite_schema` listed it.
        let age = self.ages.get(&name.to_ascii_lowercase()).ok_or_else(|| {
            DbError::Refused(format!(
                "the age of `{}` cannot be read: `sqlite_schema` does not list it",
                Escaped(&name)
            ))
        })?;
        let restated = self
            .triggers
            .get(&name.to_ascii_lowercase())
            .cloned()
            .unwrap_or_default();
        Ok(Some(RebuildBaseline {
            text: stored.map(|table| table.sql.clone()),
            layout,
            statistics: self.statistics(c)?.contains(runs_as),
            age: *age,
            restated,
        }))
    }

    fn statistics(&self, c: &Connection) -> Result<&HashSet<String>, DbError> {
        if let Some(read) = self.statistics.get() {
            return Ok(read);
        }
        let mut read = HashSet::new();
        if !pragma::table(c, "sqlite_stat1")?.is_empty() {
            let rows = c.query(
                "SELECT DISTINCT tbl FROM main.sqlite_stat1 WHERE typeof(tbl) = 'text'",
                &[],
            )?;
            for row in &rows {
                read.insert(row.text(0)?.to_owned());
            }
        }
        Ok(self.statistics.get_or_init(|| read))
    }

    /// What stops a table being rebuilt, asked when the plan is made, with the
    /// facts it is made from (`layout`, from [`Snapshot::baseline`]). The run
    /// asks again: it is the same functions [`precheck`] asks, and one more, the
    /// foreign keys of the database that name the table. A table the database
    /// does not hold or holds in a way no rebuild writes back, an index no
    /// declaration holds, a foreign key that names it, and more rows than
    /// `max_rows`. A trigger is no reason: it is written again (DEC-2950.44).
    ///
    /// The words are the precheck's, without its prefix.
    pub fn refusal_to_plan(
        &self,
        c: &Connection,
        table: &TableName,
        layout: &StoredLayout,
        max_rows: u64,
    ) -> Result<Option<String>, DbError> {
        let name = &table.name;
        let stored = self.stored(name);
        let held = self.left_out.get(&name.to_ascii_lowercase());
        let left_out = held
            .into_iter()
            .flatten()
            .filter_map(|at| self.assembled.left_out.get(*at));
        let Some(lost) = unrestatable_in(c, &self.raw, &self.assembled, left_out, stored, name)?
        else {
            return Ok(Some("the database has no such table".to_owned()));
        };
        if let Some(why) = lost_in_text(&lost) {
            return Ok(Some(why));
        }
        if let Some(why) = undeclared_index(c, name, layout)? {
            return Ok(Some(why));
        }
        over_row_cap(c, table, max_rows)
    }
}

/// Each foreign key a table of `main` holds, as the table that has it and the
/// pragma's row, but of the tables `known` says the caller has the keys of. Every
/// other `table` of `sqlite_schema` is asked, whatever the reader makes of it:
/// SQLite takes a table that stands under a virtual table's shadow name for that
/// table's, by the name alone, and its keys stay (#2950). A table that cannot be
/// asked is an error, never one with no key. The pragma loads no virtual table's
/// module, so a module this library lacks stops nothing.
fn keys_held(
    c: &Connection,
    known: impl Fn(&str) -> bool,
) -> Result<Vec<(String, Record)>, DbError> {
    let tables = c.query(
        "SELECT name FROM main.sqlite_schema WHERE type = 'table' ORDER BY name",
        &[],
    )?;
    let mut held = Vec::new();
    for row in &tables {
        let child = row.text(0)?;
        if known(child) {
            continue;
        }
        for key in pragma::foreign_keys(c, child)? {
            held.push((child.to_owned(), key));
        }
    }
    Ok(held)
}

/// Where each table's entries stand in a list of the catalog, by its folded name.
fn places<'a>(tables: impl Iterator<Item = &'a str>) -> HashMap<String, Vec<usize>> {
    let mut places: HashMap<String, Vec<usize>> = HashMap::new();
    for (at, table) in tables.enumerate() {
        places
            .entry(table.to_ascii_lowercase())
            .or_default()
            .push(at);
    }
    places
}

/// The table's name as stored, and the order of the parts the reader holds, from
/// a catalog that is already read.
fn layout_in(
    c: &Connection,
    raw: &RawCatalog,
    assembled: &Assembled,
    stored: Option<&RawTable>,
    table: &str,
) -> Result<Option<(String, StoredLayout)>, DbError> {
    let read = stored.and_then(|stored| {
        let name = TableName::new("main", &stored.name);
        Some((
            assembled.pulled.schema.tables.get(&name)?,
            assembled.declared.get(&stored.name)?,
            &stored.name,
        ))
    });
    let Some((read, declared, name)) = read else {
        // There and not read is not absent.
        let there = stored.is_some()
            || unread(c, table)?.is_some()
            || raw
                .virtuals
                .iter()
                .chain(&raw.intermediates)
                .any(|n| ident::same(n, table));
        if there {
            return Err(DbError::Refused(format!(
                "the order of the parts of `{}` cannot be read: the table is not read",
                Escaped(table)
            )));
        }
        return Ok(None);
    };
    let mut layout = declared.clone();
    // Declared and left out of the model is not a part of the table here.
    layout.keys.retain(|key| match key {
        StoredKey::Primary => read.primary_key.is_some(),
        StoredKey::Unique(name) => read.unique.contains_key(name),
    });
    layout.checks.retain(|n| read.checks.contains_key(n));
    layout
        .foreign_keys
        .retain(|n| read.foreign_keys.contains_key(n));
    // `index_list` gives the newest first, which is the order SQLite takes them
    // in.
    let listed = pragma::sorted(pragma::indexes(c, name)?, |index| {
        index.integer(index_list::SEQ)
    })?;
    layout.indexes.clear();
    for index in listed.iter().rev() {
        let made = index.text(index_list::NAME)?;
        if index.text(index_list::ORIGIN)? == "c" && read.indexes.contains_key(made) {
            layout.indexes.push(made.into());
        }
    }
    Ok(Some((name.clone(), layout)))
}

/// Whether `sqlite_stat1` holds rows under exactly `name`. `DROP TABLE` removes
/// those and no others, so rows under another spelling are not lost with the
/// table. No such table is no statistics; one that cannot be read is an error.
fn has_statistics(c: &Connection, name: &str) -> Result<bool, DbError> {
    if pragma::table(c, "sqlite_stat1")?.is_empty() {
        return Ok(false);
    }
    let rows = c.query(
        "SELECT 1 FROM main.sqlite_stat1 WHERE tbl = ?1 LIMIT 1",
        &[Value::Text(name.to_owned())],
    )?;
    Ok(!rows.is_empty())
}

/// Why the order the database holds the table's parts in is not the plan's.
fn moved(planned: &StoredLayout, held: &StoredLayout) -> Option<String> {
    let keys = |keys: &[StoredKey]| {
        let shown: Vec<String> = keys
            .iter()
            .map(|key| match key.unique() {
                None => "the primary key".to_owned(),
                Some(name) => format!("`{}`", name.shown()),
            })
            .collect();
        shown.join(", ")
    };
    let names = |names: &[pbps_model::ObjectLocalName]| escaped(names.iter().map(|n| n.raw()));
    let (what, now, then) = if held.keys != planned.keys {
        ("keys", keys(&held.keys), keys(&planned.keys))
    } else if held.checks != planned.checks {
        ("checks", names(&held.checks), names(&planned.checks))
    } else if held.foreign_keys != planned.foreign_keys {
        (
            "foreign keys",
            names(&held.foreign_keys),
            names(&planned.foreign_keys),
        )
    } else if held.indexes != planned.indexes {
        ("indexes", names(&held.indexes), names(&planned.indexes))
    } else {
        return None;
    };
    Some(format!(
        "its {what}, in the order the database holds them, are ({now}) and the plan was made for \
         ({then}); plan again"
    ))
}

/// Why the rebuild cannot write back what the table's own text holds, or `None`
/// where it holds nothing of the kind.
fn lost_in_text(lost: &[Unrestatable]) -> Option<String> {
    if lost.is_empty() {
        return None;
    }
    let lost: Vec<String> = lost.iter().map(described).collect();
    Some(format!(
        "the rebuild cannot write back what the table's own text holds: {}",
        lost.join("; ")
    ))
}

/// The first index of `table` the declarations do not hold, which `DROP TABLE`
/// would take and the rebuild would not write again. A file with an index the
/// reader leaves out is refused before any plan, so this is the refusal for one
/// the declarations do not know (DEC-2950.44).
fn undeclared_index(
    c: &Connection,
    table: &str,
    layout: &StoredLayout,
) -> Result<Option<String>, DbError> {
    for index in pragma::indexes(c, table)? {
        let name = index.text(index_list::NAME)?;
        if index.text(index_list::ORIGIN)? == "c"
            && !layout
                .indexes
                .iter()
                .any(|known| ident::same(known.raw(), name))
        {
            return Ok(Some(format!(
                "the index `{}` is not one the declarations hold, and would be gone",
                Escaped(name)
            )));
        }
    }
    Ok(None)
}

/// The triggers of `table`, oldest first, as `sqlite_schema` stores them, by the
/// catalog's own `tbl_name`, read now: the precheck asks the present state, and
/// the plan reads them once for all its tables ([`Snapshot::read`]): nothing of a body is read to say whose it is. A
/// row whose text is missing or is not text is refused by the trigger's name,
/// never read as a trigger with no text.
fn restated_of(c: &Connection, table: &str) -> Result<Vec<Restated>, DbError> {
    #[cfg(test)]
    tests::TRIGGER_READS.with(|count| count.set(count.get() + 1));
    c.query(
        "SELECT name, sql FROM main.sqlite_schema WHERE type = 'trigger' \
         AND tbl_name = ?1 COLLATE NOCASE ORDER BY rowid",
        &[Value::Text(table.to_owned())],
    )?
    .iter()
    .map(|row| restated_row(row, 0, 1))
    .collect()
}

/// A trigger row of `sqlite_schema` as the plan holds it, its name and its text
/// at the two places given.
fn restated_row(row: &Record, name: usize, text: usize) -> Result<Restated, DbError> {
    let name = row.text(name)?.to_owned();
    let Ok(Some(text)) = row.optional_text(text) else {
        return Err(DbError::Refused(format!(
            "the trigger `{}` has no stored text a rebuild could write again",
            Escaped(&name)
        )));
    };
    Ok(Restated {
        name,
        text: text.to_owned(),
    })
}

/// Why the table's triggers are not what the plan restates, or `None`: every
/// stored trigger is one the plan lists with the text it listed, every listed
/// one is there, and they stand in the order the plan wrote them. Nothing of a
/// text is read.
fn restated_moved(
    c: &Connection,
    table: &str,
    check: &RebuildCheck,
) -> Result<Option<String>, DbError> {
    let stored = restated_of(c, table)?;
    for object in &stored {
        let Some(listed) = check
            .restated
            .iter()
            .find(|r| ident::same(&r.name, &object.name))
        else {
            return Ok(Some(format!(
                "the trigger `{}` is on the table and the plan does not list it",
                Escaped(&object.name)
            )));
        };
        if listed.text != object.text {
            return Ok(Some(format!(
                "the stored text of the trigger `{}` is not the text the plan holds",
                Escaped(&object.name)
            )));
        }
    }
    for listed in &check.restated {
        if !stored.iter().any(|o| ident::same(&o.name, &listed.name)) {
            return Ok(Some(format!(
                "the plan lists the trigger `{}` and the table does not have it",
                Escaped(&listed.name)
            )));
        }
    }
    let order = |of: &[Restated]| -> Vec<String> {
        of.iter().map(|o| o.name.to_ascii_lowercase()).collect()
    };
    if order(&stored) != order(&check.restated) {
        return Ok(Some(
            "the table's triggers are not in the order the plan holds them".to_owned(),
        ));
    }
    Ok(None)
}

/// Why a table the plan restates something of cannot carry the schema test: the
/// plan refuses it when it is made, once, and the statements never meet it.
pub const NO_TEST_COLUMN: &str = "every column of the table is named as the row's number, and \
     SQLite's schema test cannot be asked through it, which the triggers the rebuild writes \
     again need";

/// The column the schema test renames to itself, among `columns` in table
/// order: the first whose name the engine does not refuse for that statement
/// (`cannot rename from rowid alias`, measured for `oid`, `rowid` and `_rowid_`
/// in every case and quoting, and for nothing else about a column or a table,
/// DEC-2950.44). One pick, for the plan's one target: asked of the stored table
/// by the precheck, of the rebuilt one by the statements, and of both by the plan,
/// which refuses a table with none.
pub fn schema_test_column<'a>(columns: impl IntoIterator<Item = &'a str>) -> Option<&'a str> {
    columns
        .into_iter()
        .find(|name| !crate::emit::is_rowid_name(name))
}

/// SQLite's own schema test, run where nothing is kept of it: with
/// `legacy_alter_table` off, a rename of a column to itself makes the engine read
/// every view and trigger of the schema again and report the first that fails,
/// by name. It also rewrites the stored text of every object that spells the
/// column another way, so it runs in a savepoint that is rolled back, which
/// leaves the schema, the counters and everything else of the connection as it
/// was (measured, DEC-2950.44). `Ok(None)` where it passes.
fn schema_test(c: &Connection, table: &str, column: &str) -> Result<Option<String>, DbError> {
    let legacy = c.query("PRAGMA legacy_alter_table", &[])?;
    if legacy.first().map(|row| row.integer(0)).transpose()? != Some(0) {
        return Err(DbError::Refused(
            "SQLite's schema test cannot be asked while legacy_alter_table is on".to_owned(),
        ));
    }
    // Both names are quoted before the savepoint opens: nothing that can fail
    // stands between it and its rollback, so none is left open on the
    // connection.
    let (table, column) = (quoted(table)?, quoted(column)?);
    c.execute_batch("SAVEPOINT pbps_schema_test")?;
    let asked = c.execute(
        &format!("ALTER TABLE main.{table} RENAME COLUMN {column} TO {column}"),
        &[],
    );
    c.execute_batch("ROLLBACK TO pbps_schema_test; RELEASE pbps_schema_test")?;
    match asked {
        Ok(_) => Ok(None),
        Err(DbError::Driver {
            code: Some(code),
            message,
            ..
        }) if code.parse::<i64>().is_ok_and(|code| code & 0xff == 1) => Ok(Some(message)),
        Err(other) => Err(other),
    }
}

/// Every trigger of `main`: its name, then its table.
fn triggers(c: &Connection) -> Result<Vec<Record>, DbError> {
    c.query(
        "SELECT name, tbl_name FROM main.sqlite_schema WHERE type = 'trigger'",
        &[],
    )
}

/// What a rebuild is refused for a table that holds more rows than its cap, or
/// `None` (DEC-2950.30). One function for the precheck, which asks it where the
/// plan runs, and for [`Snapshot::refusal_to_plan`], which asks it when the plan
/// is made.
///
/// One plain `count(*)`, which decides and says the number. SQLite answers it
/// by counting the entries of the smallest b-tree, without reading a row:
/// measured on the bundled library, it is quicker than a count bounded at the
/// cap plus one, over a million rows and over four million (DEC-2950.32).
pub fn over_row_cap(
    c: &Connection,
    table: &TableName,
    max_rows: u64,
) -> Result<Option<String>, DbError> {
    let sql = ["SELECT count(*) FROM main.", &quoted(&table.name)?].concat();
    let held = c.query(&sql, &[])?;
    let Some(row) = held.first() else {
        return Err(DbError::Refused(format!(
            "the rows of `{}` could not be counted",
            Escaped(&table.name)
        )));
    };
    let all = row.integer(0)?;
    // A count is never negative.
    if u64::try_from(all).is_ok_and(|all| all <= max_rows) {
        return Ok(None);
    }
    let rows = if all == 1 { "row" } else { "rows" };
    Ok(Some(format!(
        "the table holds {all} {rows} and a rebuild copies at most {max_rows}; it writes every \
         row again and holds the writers off while it does"
    )))
}

#[cfg(test)]
thread_local! {
    /// How many probe connections this thread opened, which a test counts.
    static PROBES_OPENED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The engine's own test of a default, on a connection of its own (DEC-3544.7).
/// Whether `ADD COLUMN` takes a default does not depend on the database but on
/// the library and its settings, so it is asked of a private in-memory
/// database of the same library, opened and set up as every connection of this
/// tool is: nothing is run on the apply's connection, which keeps its
/// `last_insert_rowid()`, `changes()` and `total_changes()` (a `NOT NULL
/// DEFAULT (last_insert_rowid())` column the copy fills would otherwise read the
/// probe's), its hooks and its transaction. One connection serves every column
/// of a precheck, each asked as a column of its own name.
struct DefaultProbe {
    engine: Connection,
    asked: std::cell::Cell<usize>,
}

impl DefaultProbe {
    /// Opens the connection and its one-row table, which the engine's test
    /// needs (it adds a default in place only where no row holds a value for it).
    fn open() -> Result<Self, DbError> {
        let engine = Connection::open_in_memory()?;
        engine.execute_batch("CREATE TABLE p(x); INSERT INTO p VALUES (1)")?;
        #[cfg(test)]
        PROBES_OPENED.with(|opened| opened.set(opened.get() + 1));
        Ok(Self {
            engine,
            asked: std::cell::Cell::new(0),
        })
    }

    /// Whether the engine's own `ADD COLUMN` takes `default` on a table that
    /// has a row: the test the text of a default only approximates. An answer
    /// that cannot be read is an error, and a refusal.
    fn adds_in_place(&self, default: &str) -> Result<bool, DbError> {
        self.asked.set(self.asked.get() + 1);
        // The driver says "more than one statement" only when it can prepare
        // the rest: a tail that does not prepare (`1; DROP TABLE main.t`, with
        // no such table here) comes back as that statement's own SQL error,
        // which would read as the engine's judgement. A `;` outside a string,
        // a name or a comment is the second statement, and an error.
        if lexis::pieces(default)
            .iter()
            .any(|piece| matches!(piece, lexis::Piece::Code(code) if code.contains(';')))
        {
            return Err(holds_two_statements(default));
        }
        // One prepared statement, which the driver refuses with more text
        // behind it: the default comes from a declaration, or from a saved plan
        // edited by hand and guarded by its checksum alone. A text of two
        // statements is an error and not an answer.
        judged(
            self.engine.execute(
                &format!(
                    "ALTER TABLE p ADD COLUMN c{} DEFAULT {default}",
                    self.asked.get()
                ),
                &[],
            ),
            default,
        )
    }
}

fn holds_two_statements(default: &str) -> DbError {
    DbError::Refused(format!(
        "the default `{}` holds more than one statement",
        Escaped(default)
    ))
}

/// What the engine's answer to the probe's `ALTER` says. Only the engine's own
/// SQL error for that statement (result code `SQLITE_ERROR`, the code of a
/// syntax error, of "non-constant default" and of a missing collation, whose
/// extended code is 257: measured) is "not added in place". A text of two
/// statements, a busy or locked database, an interrupt, a full or unreadable
/// store are not the engine's judgement of the default, and are errors: the
/// rebuild is not told that nothing was there to fill (DEC-3544.7).
fn judged(added: Result<u64, DbError>, default: &str) -> Result<bool, DbError> {
    match added {
        Ok(_) => Ok(true),
        // The driver has no typed variant for it, only this message and no code;
        // reworded, it falls to the last arm and is still an error.
        Err(DbError::Driver {
            code: None,
            message,
            ..
        }) if message == "Multiple statements provided" => Err(holds_two_statements(default)),
        Err(DbError::Driver {
            code: Some(code), ..
        }) if code.parse::<i64>().is_ok_and(|code| code & 0xff == 1) => Ok(false),
        Err(other) => Err(other),
    }
}

/// Why a rebuild that changes the table's primary key would move a foreign key
/// of another table without a word, or `None`. A key that names no column of its
/// parent binds to whatever the primary key is: writing the parent again with
/// another moves it. One function for the precheck, which asks where the plan
/// runs, and for the plan, which asks when it is made (DEC-2950.43).
pub fn moves_with_the_key(c: &Connection, tables: &[&str]) -> Result<Option<String>, DbError> {
    // One scan of the keys for every name the table can be held under (#3536).
    for (child, key) in keys_held(c, |_| false)? {
        let parent = key.text(foreign_key_list::TABLE)?;
        if tables.iter().any(|table| ident::same(parent, table))
            && key.optional_text(foreign_key_list::TO)?.is_none()
        {
            return Ok(Some(format!(
                "its primary key changes, and a foreign key of `{}` references the table \
                 without naming a column, so it would move with the key",
                Escaped(&child)
            )));
        }
    }
    Ok(None)
}

/// Whether a rebuild of `before` into `after` changes the primary key.
pub fn changes_the_key(before: &Table, after: &Table) -> bool {
    crate::emit::table_rebuild::key_columns(before)
        != crate::emit::table_rebuild::key_columns(after)
}

/// The names the database holds for what the plan renames, by the names the plan
/// gives them: a rebuild is written under the new names, after the renames,
/// while every check of the database the plan makes reads it as it stands
/// (DEC-3544.4). Built once from the plan's `RenameTable` and `RenameColumn`.
#[derive(Debug, Default)]
pub struct Held<'a> {
    tables: HashMap<&'a pbps_model::TableName, &'a pbps_model::TableName>,
    /// By the plan's table name and the column's new name.
    columns: HashMap<(&'a pbps_model::TableName, &'a ColumnName), &'a ColumnName>,
    /// The names the plan's renames take from a table of the database.
    vacated: Vec<&'a pbps_model::TableName>,
}

impl<'a> Held<'a> {
    pub fn of(changes: &'a [pbps_model::PlannedChange]) -> Self {
        use pbps_model::{Change, ColumnChange, TableChange};
        let mut held = Self::default();
        for planned in changes {
            if let Change::Table(TableChange::RenameTable { from, to, .. }) = &planned.change {
                held.tables.insert(to, from);
                held.vacated.push(from);
            } else if let Change::Column(ColumnChange::RenameColumn {
                table, from, to, ..
            }) = &planned.change
            {
                held.columns.insert((table, to), from);
            }
        }
        held
    }

    /// The name the database holds the table the plan calls `name` under.
    pub fn table<'b>(&'b self, name: &'b pbps_model::TableName) -> &'b pbps_model::TableName {
        self.tables.get(name).copied().unwrap_or(name)
    }

    /// The names a key can bind to the table the plan calls `name` by when the
    /// plan's statements run: the one the database holds it under, and the one
    /// the plan gives it, which a key to a table that does not exist yet already
    /// holds (#3536). Not the one a table of the database holds now that the
    /// plan's rename takes from it: the engine rewrites a key to that table with
    /// the rename, so the key is not this table's.
    pub fn names<'b>(&'b self, name: &'b pbps_model::TableName) -> Vec<&'b str> {
        let held = self.table(name);
        let mut names = vec![held.name.as_str()];
        let vacated = self
            .vacated
            .iter()
            .any(|from| ident::same(&from.name, &name.name));
        if !vacated && !ident::same(&held.name, &name.name) {
            names.push(name.name.as_str());
        }
        names
    }

    /// The name the database holds the column the plan calls `name`, of the
    /// table the plan calls `table`, under.
    pub fn column<'b>(
        &'b self,
        table: &'b pbps_model::TableName,
        name: &'b ColumnName,
    ) -> &'b ColumnName {
        self.columns.get(&(table, name)).copied().unwrap_or(name)
    }
}

/// Why the plan's rebuilds, taken together, would change which of two child
/// tables of a parent SQLite acts on first, or `None`. Asked when the plan is
/// made, of the order its changes leave, with the words the precheck uses
/// (DEC-2950.43).
pub fn reordered_by_the_plan(
    c: &Connection,
    changes: &[pbps_model::PlannedChange],
    held: &Held,
) -> Result<Option<String>, DbError> {
    let mut sequence = crate::emit::table_rebuild::sequence(changes);
    if sequence.rebuilds.is_empty() {
        return Ok(None);
    }
    // The database still holds a renamed table under its old name, and the
    // plan's names are the new ones: a rename moves nothing in the order of the
    // tables or the keys between them, so the sequence is read under the old
    // ones (DEC-3544.4).
    let back = |name: &mut pbps_model::TableName| *name = held.table(name).clone();
    for written in sequence.rebuilds.iter_mut().chain(&mut sequence.creates) {
        for (_, key) in &mut written.foreign_keys {
            // The columns first, under the names the plan gives the tables.
            for column in &mut key.columns {
                *column = held.column(&written.table, column).clone();
            }
            for column in &mut key.references_columns {
                *column = held.column(&key.references_table, column).clone();
            }
            back(&mut key.references_table);
        }
        back(&mut written.table);
    }
    sequence.trigger_tables.iter_mut().for_each(back);
    let triggers = triggers(c)?;
    let stored = triggers
        .iter()
        .map(|trigger| Ok((trigger.text(0)?, trigger.text(1)?)))
        .collect::<Result<Vec<_>, DbError>>()?;
    let after = triggered_after(&stored, &sequence);
    reordered(c, &sequence, &after)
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
    // One reading for both answers: taken here, in the rebuild's transaction
    // and before its first statement, for this rebuild alone, so that it sees
    // what the plan's earlier steps wrote. A reading for each answer costs the
    // tables of the database twice per rebuild (#3311, DEC-3311.1).
    let raw = read_scoped(c, Some(&scope_of(c, table)?))?;
    let assembled = assemble_with_left_out(&raw);
    #[cfg(test)]
    tests::scoped_agrees(c, Some(table));
    let stored = raw.tables.iter().find(|t| ident::same(&t.name, table));
    let Some(lost) = unrestatable_in(
        c,
        &raw,
        &assembled,
        assembled.left_out.iter(),
        stored,
        table,
    )?
    else {
        return refuse("the database has no such table".to_owned());
    };
    if let Some(why) = lost_in_text(&lost) {
        return refuse(why);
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

    // `DROP TABLE` takes the indexes and triggers with it: no index but the
    // declarations', and the triggers the plan writes again, with the text it
    // was made from.
    if let Some(why) = undeclared_index(c, table, &check.layout)? {
        return refuse(why);
    }
    if let Some(why) = restated_moved(c, table, check)? {
        return refuse(why);
    }
    let triggers = triggers(c)?;
    let stored_triggers = triggers
        .iter()
        .map(|trigger| Ok((trigger.text(0)?, trigger.text(1)?)))
        .collect::<Result<Vec<_>, DbError>>()?;
    // Once for the plan, before its first statement: a schema that fails the
    // test already cannot be judged for what the rebuild writes again.
    //
    // The engine's "no such column" could not come from the column asked about:
    // it is a column of this table, which the comparison above has shown to be the
    // plan's, or the check above has found in the other.
    if let Some(test) = &check.schema_test {
        // The test is asked through a table of the plan that may be another than
        // this one, as the plan found it: a column or table it no longer has is a
        // fact, not a failure of the schema.
        let held = pragma::columns(c, &test.table.name)?;
        let found = held
            .iter()
            .map(|column| column.text(table_xinfo::NAME))
            .collect::<Result<Vec<_>, _>>()?;
        if !found.contains(&test.column.as_str()) {
            return refuse(format!(
                "`{}` no longer holds the column `{}` the plan asks the schema test through",
                Escaped(&test.table.name),
                Escaped(&test.column)
            ));
        }
        if let Some(words) = schema_test(c, &test.table.name, &test.column)? {
            return refuse(format!(
                "SQLite's own schema test, asked before the rebuild, reports: {}",
                Escaped(&words)
            ));
        }
    }

    if check.key_changes
        && let Some(why) = moves_with_the_key(c, &[table])?
    {
        return refuse(why);
    }
    if let Some(why) = over_row_cap(c, &check.table, check.max_rows)? {
        return refuse(why);
    }
    // Asked of a connection of its own, one for every column of the mark.
    if !check.written_for_default.is_empty() {
        let probe = DefaultProbe::open()?;
        for (column, default) in &check.written_for_default {
            if probe.adds_in_place(default)? {
                return refuse(format!(
                    "the engine adds `{shown}`.`{}` in place with the default `{}`, and the \
                     rebuild the plan makes instead would not leave the rows that exist what \
                     that add does",
                    column.shown(),
                    Escaped(default)
                ));
            }
        }
    }

    // The statements write the order the plan carries. The drift checksum does
    // not see an order, so this is what sees one that moved.
    let Some((name, held)) = layout_in(c, &raw, &assembled, stored, table)? else {
        return refuse("the database has no such table".to_owned());
    };
    if let Some(why) = moved(&check.layout, &held) {
        return refuse(why);
    }
    // Both ways: statistics gained would be lost in silence, and gathering them
    // where there are none would be the plan's own.
    let statistics = has_statistics(c, &name)?;
    if statistics != check.statistics {
        let (now, then) = if statistics {
            ("has statistics", "none")
        } else {
            ("has no statistics", "some")
        };
        return refuse(format!(
            "it {now} and had {then} when the plan was made; plan again"
        ));
    }

    if let Some(sequence) = &check.sequence {
        let after = triggered_after(&stored_triggers, sequence);
        if let Some(why) = reordered(c, sequence, &after)? {
            return refuse(why);
        }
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

#[cfg(test)]
thread_local! {
    /// The times [`followers`] has walked the keys on this thread.
    static FOLLOWERS_COMPUTED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// The pairs of tables [`reordered`] has compared on this thread.
    static PAIRS_VISITED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// The times [`reordered`] has worked out a table's kept keys on this thread.
    static KEPT_COMPUTED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// What a foreign key can react to. The order between two keys is asked about
/// one event at a time: what a key does on one stands whatever a plan makes it
/// do on the other.
#[derive(Debug, Clone, Copy)]
enum Event {
    Delete,
    Update,
}

impl Event {
    const ALL: [Event; 2] = [Event::Delete, Event::Update];

    fn of_stored(self, key: &ForeignKeyEntry) -> &str {
        match self {
            Event::Delete => &key.on_delete,
            Event::Update => &key.on_update,
        }
    }

    fn of_written(self, key: &ForeignKey) -> ReferentialAction {
        match self {
            Event::Delete => key.on_delete,
            Event::Update => key.on_update,
        }
    }
}

/// Whether the two are one definition: [`declares`] on every event.
pub(crate) fn restated(stored: &ForeignKey, written: &ForeignKey) -> bool {
    let stored = entry(stored);
    Event::ALL.iter().all(|e| declares(written, &stored, *e))
}

/// `key` as the database would report it, with no name.
fn entry(key: &ForeignKey) -> ForeignKeyEntry {
    let text = |c: &ColumnName| c.raw().to_owned();
    ForeignKeyEntry {
        name: None,
        parent: key.references_table.name.clone(),
        from: key.columns.iter().map(text).collect(),
        to: key
            .references_columns
            .iter()
            .map(|c| Some(text(c)))
            .collect(),
        on_delete: action(key.on_delete).to_owned(),
        on_update: action(key.on_update).to_owned(),
    }
}

/// Whether `written` does on `event` what `stored` does: over the same columns,
/// to the same parent columns, with the same action.
fn declares(written: &ForeignKey, stored: &ForeignKeyEntry, event: Event) -> bool {
    // SQLite holds a composite key's column pairs, not their order: list the
    // written ones as the stored key does before comparing by position.
    let place = |c: &ColumnName| stored.from.iter().position(|f| ident::same(c.raw(), f));
    let to = written.references_columns.iter().cloned();
    let mut pairs: Vec<_> = written.columns.iter().cloned().zip(to).collect();
    pairs.sort_by_key(|(column, _)| place(column));
    let mut written = written.clone();
    (written.columns, written.references_columns) = pairs.into_iter().unzip();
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
        && event.of_stored(stored) == action(event.of_written(&written))
}

/// The keys as the plan leaves them: a rebuilt or created table has those it is
/// written with, and a dropped table none. What connects two tables afterwards
/// is what can show their order, not what connects them now.
fn left_by(stored: &Keys, sequence: &RebuildSequence) -> Keys {
    let mut left = stored.clone();
    left.retain(|child, _| {
        let rebuilt = sequence.rebuilds.iter().map(|rebuilt| &rebuilt.table);
        !rebuilt
            .chain(&sequence.drops)
            .any(|gone| ident::same(&gone.name, child))
    });
    // After the removals: a table dropped and created again has the new keys.
    for table in sequence.rebuilds.iter().chain(&sequence.creates) {
        let written = table
            .foreign_keys
            .iter()
            .map(|(name, key)| ForeignKeyEntry {
                name: Some(name.raw().to_owned()),
                ..entry(key)
            });
        left.insert(table.table.name.clone(), written.collect());
    }
    left
}

/// The tables that carry a trigger when the plan is done: those of the `stored`
/// ones, each a name and its table, that the plan neither drops nor takes with
/// their table, and those of the ones it creates or restates. The state between
/// is not asked about: the plan's transaction runs with foreign keys off, where
/// no key acts and so no order shows (DEC-3291.3).
fn triggered_after<'a>(
    stored: &[(&'a str, &'a str)],
    sequence: &'a RebuildSequence,
) -> Vec<&'a str> {
    let standing = stored.iter().filter(|(name, on)| {
        !sequence
            .trigger_drops
            .iter()
            .any(|gone| ident::same(gone, name))
            && !sequence
                .drops
                .iter()
                .any(|gone| ident::same(&gone.name, on))
    });
    let made = sequence.trigger_tables.iter().map(|on| on.name.as_str());
    standing.map(|(_, on)| *on).chain(made).collect()
}

/// The tables that hold a key to each table, by the parent's lower-cased name.
fn children_of(keys: &Keys) -> HashMap<String, Vec<&str>> {
    let mut children: HashMap<String, Vec<&str>> = HashMap::new();
    for (child, of_child) in keys {
        for key in of_child {
            let held = children.entry(key.parent.to_ascii_lowercase()).or_default();
            if !held.iter().any(|known| ident::same(known, child)) {
                held.push(child);
            }
        }
    }
    children
}

/// `table` and every table a change to its rows can reach through a key.
fn followers<'a>(children: &HashMap<String, Vec<&'a str>>, table: &'a str) -> Vec<&'a str> {
    #[cfg(test)]
    FOLLOWERS_COMPUTED.with(|count| count.set(count.get() + 1));
    // A visited set, not a scan of what is reached: a chain of keys reaches the
    // tables after it one at a time. Nothing reads the order of the answer,
    // which is only asked whether two lists share a table or one holds a
    // trigger.
    let mut seen: HashSet<String> = HashSet::from([table.to_ascii_lowercase()]);
    let mut reached = vec![table];
    let mut at = 0;
    while at < reached.len() {
        for child in children
            .get(&reached[at].to_ascii_lowercase())
            .into_iter()
            .flatten()
        {
            if seen.insert(child.to_ascii_lowercase()) {
                reached.push(child);
            }
        }
        at += 1;
    }
    reached
}

/// Whether two keys to one parent both act on `event`, and not both only
/// refuse it. Such a pair can show its order to whatever sees the state between
/// them, which is not enumerated (DEC-2950.27).
fn both_act(a: &ForeignKeyEntry, b: &ForeignKeyEntry, event: Event) -> bool {
    let (x, y) = (event.of_stored(a), event.of_stored(b));
    x != "NO ACTION" && y != "NO ACTION" && !(x == "RESTRICT" && y == "RESTRICT")
}

/// Why the plan's rebuilds would change which of two child tables of a parent
/// SQLite takes first, where that can decide an outcome. It takes the one made
/// last first, and a rebuild makes its table the newest. Asked of the order the
/// last rebuild leaves, so tables rebuilt in the order they were made pass.
fn reordered(
    c: &Connection,
    sequence: &RebuildSequence,
    triggered: &[&str],
) -> Result<Option<String>, DbError> {
    let keys = inventory::read_all_foreign_keys(c, &inventory::read(c, &[])?.entries)?;
    let made = c.query(
        "SELECT name FROM main.sqlite_schema WHERE type = 'table' ORDER BY rowid",
        &[],
    )?;
    let dropped: HashSet<String> = sequence
        .drops
        .iter()
        .map(|gone| gone.name.to_ascii_lowercase())
        .collect();
    let mut stood = Vec::new();
    for row in &made {
        let name = row.text(0)?;
        // A table the plan drops has no order to keep.
        if !dropped.contains(&name.to_ascii_lowercase()) {
            stood.push(name);
        }
    }
    let mut left = stood.clone();
    for rebuilt in &sequence.rebuilds {
        let name = &rebuilt.table.name;
        let Some(at) = left.iter().position(|table| ident::same(table, name)) else {
            return Ok(Some(format!(
                "the plan also rebuilds `{}`, which the database does not hold; plan again",
                rebuilt.table.shown()
            )));
        };
        let newest = left.remove(at);
        left.push(newest);
    }
    // Each table's place once: a scan for it in each pair costs the cube of the
    // tables (#3311).
    let places: HashMap<&str, usize> = left.iter().enumerate().map(|(at, t)| (*t, at)).collect();
    let ends = |table: &str| places.get(table).copied();
    // What depends on one table is worked out once for it, here, and looked up
    // in the loops below: a rebuild by its table's name, and the tables a change
    // to its rows reaches (#3311, reviews of #3567).
    let mut rebuilt_by: HashMap<String, &pbps_dialect::WrittenTable> = HashMap::new();
    for rebuilt in &sequence.rebuilds {
        rebuilt_by
            .entry(rebuilt.table.name.to_ascii_lowercase())
            .or_insert(rebuilt);
    }
    let touched: Vec<bool> = stood
        .iter()
        .map(|table| rebuilt_by.contains_key(&table.to_ascii_lowercase()))
        .collect();
    let paths = left_by(&keys, sequence);
    let children = children_of(&paths);

    // The keys that stand now and still do on `event` what they did when the
    // plan is done.
    let held_by: HashMap<String, Vec<&ForeignKeyEntry>> = {
        let mut held: HashMap<String, Vec<&ForeignKeyEntry>> = HashMap::new();
        for (child, of_table) in &keys {
            held.entry(child.to_ascii_lowercase())
                .or_default()
                .extend(of_table);
        }
        held
    };
    let kept = |table: &str, event: Event| -> Vec<&ForeignKeyEntry> {
        #[cfg(test)]
        KEPT_COMPUTED.with(|count| count.set(count.get() + 1));
        let stored: Vec<&ForeignKeyEntry> = held_by
            .get(&table.to_ascii_lowercase())
            .cloned()
            .unwrap_or_default();
        let Some(rebuilt) = rebuilt_by.get(&table.to_ascii_lowercase()) else {
            return stored;
        };
        // A key the file holds no name for (the model's is a digest of its
        // definition) goes by its definition alone.
        let stays = matched(
            &stored,
            &rebuilt.foreign_keys,
            |key, (name, _)| {
                let stored = key.name.as_deref();
                stored.is_some_and(|stored| ident::same(stored, name.raw()))
            },
            |key, (_, written)| declares(written, key, event),
        );
        stored
            .into_iter()
            .zip(stays)
            .filter_map(|(key, stays)| stays.map(|_| key))
            .collect()
    };
    let triggered: HashSet<String> = triggered.iter().map(|on| on.to_ascii_lowercase()).collect();
    let has_trigger = |tables: &[&str]| {
        tables
            .iter()
            .any(|t| triggered.contains(&t.to_ascii_lowercase()))
    };

    // Each table's kept keys once, by event: asked inside the pair loops they
    // were computed again for every pair, the cube of the children of one parent.
    let kept_of: Vec<[(Event, Vec<&ForeignKeyEntry>); 2]> = stood
        .iter()
        .map(|table| Event::ALL.map(|event| (event, kept(table, event))))
        .collect();

    // Of two children, one's order shows to the other only through following
    // keys or a trigger: each table's followers, and whether one carries a
    // trigger, worked out the first time a pair asks for the table, and once.
    // A plan with no inverted pair asks for none (a chain of N keys has N
    // followers of its first table).
    let reach: Vec<OnceCell<(Vec<&str>, bool)>> = stood.iter().map(|_| OnceCell::new()).collect();
    let reaches = |at: usize| {
        reach[at].get_or_init(|| {
            let of = followers(&children, stood[at]);
            let triggers = has_trigger(&of);
            (of, triggers)
        })
    };

    for (at, older) in stood.iter().enumerate() {
        // Only a rebuilt table can be part of a pair that changes order: the
        // tables it leaves be keep theirs, and each rebuilt one is appended after
        // them, so an untouched older table is never newer than a later one
        // (#3311). A table the plan drops is not in `stood`, and one it creates
        // is not asked about, so neither moves another.
        if !touched[at] {
            continue;
        }
        let mine = &kept_of[at];
        if mine.iter().all(|(_, keys)| keys.is_empty()) {
            continue;
        }
        for (other, newer) in stood.iter().enumerate().skip(at + 1) {
            #[cfg(test)]
            PAIRS_VISITED.with(|count| count.set(count.get() + 1));
            if ends(older) < ends(newer) {
                continue;
            }
            let Some(shared) =
                mine.iter()
                    .zip(&kept_of[other])
                    .find_map(|((event, mine), (_, theirs))| {
                        theirs.iter().copied().find(|key| {
                            mine.iter().any(|own| {
                                ident::same(&own.parent, &key.parent) && both_act(own, key, *event)
                            })
                        })
                    })
            else {
                continue;
            };
            let ((first, first_triggers), (second, second_triggers)) =
                (reaches(at), reaches(other));
            if *first_triggers
                || *second_triggers
                || first
                    .iter()
                    .any(|t| second.iter().any(|o| ident::same(o, t)))
            {
                let (older, newer) = (Escaped(older), Escaped(newer));
                let parent = Escaped(&shared.parent);
                return Ok(Some(format!(
                    "`main.{older}` and `main.{newer}` both have foreign keys to `{parent}`, and \
                     `{newer}` was made after `{older}`; SQLite acts on the newer table first, and \
                     this plan would change which of the two is newer, which can change what a \
                     delete or an update on `{parent}` does. A rebuild does not rebuild other \
                     tables to keep that order"
                )));
            }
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
pub(crate) mod tests;
