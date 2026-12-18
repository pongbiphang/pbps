//! Drop-blocker evaluation over SQLite's [`Inventory`] (#2950).
//!
//! Shared by `PlanSession::check_final_order` and `ApplySession::drop_blockers`.
//! Reuses [`super::require_stored_sql`] and [`super::sql_may_read`].

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Display;

use pbps_db::DbError;
use pbps_db::impact::DropReport;
use pbps_model::escape::Escaped;
use pbps_model::physical_sources::{PhysicalSources, Source};
use pbps_model::plan_names::At;
use pbps_model::{
    Change, ChangeSet, ColumnChange as CC, ColumnRef, ConstraintChange as KC, IndexChange,
    ModuleChange as MC, ModuleKind, ObjectLocalName, Schema, TableChange, TableName,
};

use super::{
    ColumnEntry, EntryKind, ForeignKeyEntry, IndexEntry, Inventory, SchemaEntry, TableColumns,
    require_stored_sql, sql_may_read,
};
use crate::catalog::text;
use crate::emit::{need, table_rebuild};
use crate::{ident, lexis};

/// What the drop check asks of one change, in two kinds kept apart by what
/// answers them: an [`Inspect`] needs the catalog (what reads the thing that is
/// dropped), and everything else the plan answers by itself ([`plan_refusal`]).
/// A caller that has only the plan therefore never reads the catalog for a
/// change the plan answers.
enum Inspect<'a> {
    Table(&'a TableName),
    Column(&'a ColumnRef),
    Index(&'a TableName, &'a ObjectLocalName),
}

/// The change as a drop the catalog must be asked about, or `None`. Cheap: no
/// refusal's words are built.
fn inspected(change: &Change) -> Option<Inspect<'_>> {
    if let Change::Table(TableChange::DropTable {
        name,
        detach_from: None,
        ..
    }) = change
    {
        return Some(Inspect::Table(name));
    }
    if let Change::Column(CC::DropColumn { column, .. }) = change {
        return Some(Inspect::Column(column));
    }
    if let Change::Index(IndexChange::DropIndex { table, name }) = change {
        return Some(Inspect::Index(table, name));
    }
    None
}

/// Why the plan alone refuses the change at `index`, or `None`: no statement
/// does it in place and a table rebuild writes it, or SQLite has no form of it.
/// With no connection: `created` is the plan's created tables and `part` says
/// whether a rebuild writes the change, both read once by the caller.
fn plan_refusal(created: &need::Created<'_>, part: bool, change: &Change) -> Option<String> {
    // The cheap questions first. A key of a table the plan creates is written
    // inside that `CREATE` and asks nothing: one lookup, before any refusal's
    // words are built.
    // A drop the catalog answers is not the plan's to refuse (a rowid-named
    // column is the emitter's, after the dependency questions).
    if created.hold_the_key(change) || inspected(change).is_some() {
        return None;
    }
    if let Change::Table(TableChange::DropTable { .. }) = change {
        return Some("SQLite does not support partitions".into());
    }
    // What no statement does is the rebuild's, and one function says which; the
    // refusal is the emitter's own, so a plan reads the same from either. A
    // table rebuild writes what no statement can, so its part is not refused
    // for that (a column or an index it leaves out is asked about as in place:
    // a `SELECT *` view loses the column and still resolves, DEC-2950.25).
    if let Some(why) = need::reason(change) {
        return (!part).then(|| {
            format!(
                "SQLite has no statement for this, and the plan holds no table rebuild that \
                 writes it (one is planned only against a database, `pbps plan --db` or \
                 `--env`): {why}"
            )
        });
    }
    if let Change::Column(CC::AlterColumnNumbering { column, .. }) = change {
        return Some(format!(
            "SQLite does not support identity or sequence numbering on `{}`",
            column.shown()
        ));
    }
    None
}

/// What the plan alone refuses, in plan order, or `Ok`: the first of the
/// changes that no connection is needed to answer. One pass to place the
/// rebuilds' parts and one lookup per change. Callers ask it before they build the plan's
/// names or read the catalog, so a plan with a refusal of this kind reads
/// nothing.
pub fn refusals_from_the_plan(changes: &ChangeSet) -> Result<(), DbError> {
    refuse_from(&changes.changes)
}

fn refuse_from(changes: &[pbps_model::PlannedChange]) -> Result<(), DbError> {
    let created = need::Created::of(changes);
    // A plan with no rebuild has no part, and builds no list to say so.
    let rebuilds = changes
        .iter()
        .any(|p| matches!(p.change, Change::Table(TableChange::RebuildTable { .. })));
    let heads = if rebuilds {
        table_rebuild::heads(changes)
    } else {
        Vec::new()
    };
    for (at, p) in changes.iter().enumerate() {
        let part = heads.get(at).copied().flatten().is_some();
        if let Some(why) = plan_refusal(&created, part, &p.change) {
            return Err(DbError::Refused(why));
        }
    }
    Ok(())
}

/// Whether `changes` holds a drop whose dependents only the catalog can name:
/// the one question that decides whether the catalog is read at all.
#[must_use]
pub fn has_drop_blocker_target(changes: &ChangeSet) -> bool {
    changes
        .changes
        .iter()
        .any(|p| inspected(&p.change).is_some())
}

/// Stored catalog table names whose columns and indexes [`super::read_for_drops`] reads.
pub(super) fn inspected_tables(sources: &PhysicalSources<'_>) -> Vec<String> {
    let mut tables: Vec<String> = sources
        .names()
        .changes()
        .iter()
        .enumerate()
        .filter_map(|(i, p)| match inspected(&p.change) {
            Some(Inspect::Column(c)) => match sources.source(c, At::Before(i)) {
                Source::Stored(s) => Some(s.table),
                Source::Created { .. } | Source::Retired | Source::Unavailable => None,
            },
            Some(Inspect::Index(t, _)) => match sources.table_source(t, At::Before(i)) {
                Source::Stored(s) => Some(s),
                Source::Created { .. } | Source::Retired | Source::Unavailable => None,
            },
            Some(Inspect::Table(_)) | None => None,
        })
        .filter(|t| ident::same(&t.schema, crate::validate::SCHEMA))
        .map(|t| t.name)
        .collect();
    tables.sort();
    tables.dedup();
    tables
}

fn stored<A>(source: Source<A>, kind: &str, shown: impl Display) -> Result<Option<A>, DbError> {
    match source {
        Source::Stored(val) => Ok(Some(val)),
        Source::Created { .. } => Ok(None),
        Source::Retired | Source::Unavailable => Err(DbError::Refused(format!(
            "SQLite drop_blockers: physical source for {kind} `{shown}` is unavailable"
        ))),
    }
}

/// A foreign key as a message names it, its names as the catalog spells them.
/// For a field the renderer escapes; a message built here takes
/// [`describe_fk`].
pub(super) fn fk_label(child: &str, fk: &ForeignKeyEntry) -> String {
    match &fk.name {
        Some(n) => format!("foreign key `{n}` on table `main.{child}`"),
        None => format!(
            "foreign key on table `main.{child}` ({})",
            fk.from.join(", ")
        ),
    }
}

fn describe_fk(child: &str, fk: &ForeignKeyEntry) -> String {
    Escaped(&fk_label(child, fk)).to_string()
}

fn plain_unique_key(ix: &IndexEntry) -> Option<BTreeMap<String, String>> {
    if !ix.unique || ix.partial || ix.keys.is_empty() {
        return None;
    }
    let mut map = BTreeMap::new();
    for (col, coll) in &ix.keys {
        if map
            // SQLite compares a collation's name without regard to ASCII case.
            .insert(
                ident::fold(col.as_deref()?).into_owned(),
                coll.to_ascii_lowercase(),
            )
            .is_some()
        {
            return None;
        }
    }
    Some(map)
}

/// A foreign key as the drop check compares them: its columns, its parent, and
/// the parent's columns, or none where the key names none.
type ForeignKeyShape = (Vec<String>, String, Option<Vec<String>>);

#[cfg(test)]
thread_local! {
    /// Names folded to match the stored keys of a rebuilt table against the
    /// declared ones; what the test of its shape counts.
    pub(super) static FOLDED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// `ident::fold`, counted in tests.
fn folded(name: &str) -> String {
    #[cfg(test)]
    FOLDED.with(|count| count.set(count.get() + 1));
    ident::fold(name).into_owned()
}

struct State<'a> {
    inv: &'a Inventory,
    sources: &'a PhysicalSources<'a>,
    fks: BTreeMap<String, Vec<ForeignKeyEntry>>,
    views: Vec<(String, Option<String>)>,
    triggers: Vec<(&'a SchemaEntry, &'a str)>,
    dropped_indexes: BTreeSet<(String, String)>,
    /// The columns a table's primary key has once the plan has changed it, by
    /// the table's folded name: the key it stands on no longer holds a column
    /// the plan leaves out of it (DEC-3544.2).
    new_keys: BTreeMap<String, BTreeSet<String>>,
}

/// Evaluates catalog drop blockers for every table, column and index drop in
/// `sources` against `inventory`, clearing blockers removed earlier in the
/// plan, refusing rebuild-requiring/unsupported changes, and treating absent
/// targets and unreadable/missing metadata as errors.
///
/// A trigger the `recorded` schema declares blocks nothing here: the differ
/// refuses one left naming a removed name (DEC-3093.6), the plan takes down and
/// makes again the ones DEC-3093.5 says, and the engine itself and the
/// rehearsal answer for the rest.
/// What blocks is a trigger nobody declares, which this plan can neither edit
/// nor make again.
pub fn drop_blockers(
    inventory: &Inventory,
    sources: &PhysicalSources<'_>,
    recorded: &Schema,
) -> Result<Vec<DropReport>, DbError> {
    let changes = sources.names().changes();
    // What the plan alone refuses comes first and is returned whole, as callers
    // that hold only the plan ask it before reading the catalog
    // ([`refusals_from_the_plan`]); asked again here so that this function
    // refuses what it cannot handle whoever calls it. It is a pass over the
    // changes, not a read.
    refuse_from(changes)?;
    if !changes.iter().any(|p| inspected(&p.change).is_some()) {
        return Ok(Vec::new());
    }
    let Some(all_fks) = &inventory.foreign_keys else {
        return Err(DbError::BadRow(
            "SQLite drop_blockers requires foreign-key metadata to be read from the catalog".into(),
        ));
    };
    let (mut views, mut triggers) = (Vec::new(), Vec::new());
    for entry in &inventory.entries {
        match entry.kind {
            EntryKind::View => {
                let sql = require_stored_sql(entry)?;
                let body = text::view(&entry.name, sql)
                    .map(|v| v.body)
                    .unwrap_or_else(|_| sql.to_owned());
                views.push((entry.name.clone(), Some(body)));
            }
            EntryKind::Trigger => {
                let sql = require_stored_sql(entry)?;
                if !super::declares_trigger(recorded, &entry.name) {
                    triggers.push((entry, sql));
                }
            }
            EntryKind::Table | EntryKind::Index => {}
        }
    }
    let mut state = State {
        inv: inventory,
        sources,
        fks: all_fks.clone(),
        views,
        triggers,
        dropped_indexes: BTreeSet::new(),
        new_keys: BTreeMap::new(),
    };
    let mut reports = Vec::new();
    for (index, p) in changes.iter().enumerate() {
        if let Some(op) = inspected(&p.change) {
            let (target, blocking) = state.check(index, op)?;
            reports.push(DropReport {
                change_index: index,
                target,
                blocking: blocking.into_iter().collect(),
            });
        }
        state.apply_step(index, &p.change);
    }
    Ok(reports)
}

impl<'a> State<'a> {
    fn find_table(&self, table: &TableName) -> Result<&'a str, DbError> {
        let shown = table.shown();
        if !ident::same(&table.schema, crate::validate::SCHEMA) {
            return Err(DbError::Refused(format!(
                "SQLite manages only schema `main`, not `{shown}`"
            )));
        }
        self.inv
            .entries
            .iter()
            .find(|e| e.kind == EntryKind::Table && ident::same(&e.name, &table.name))
            .map(|e| e.name.as_str())
            .ok_or_else(|| DbError::Refused(format!("table `{shown}` is not in SQLite's catalog")))
    }

    fn find_columns(&self, table: &str) -> Result<&'a [ColumnEntry], DbError> {
        let t = Escaped(table);
        match self
            .inv
            .columns
            .iter()
            .find(|(k, _)| ident::same(k, table))
            .map(|(_, v)| v)
        {
            Some(TableColumns::Columns(cols)) => Ok(cols.as_slice()),
            Some(TableColumns::Absent) => Err(DbError::Refused(format!(
                "table `main.{t}` is not in SQLite's catalog"
            ))),
            Some(TableColumns::Virtual) => Err(DbError::Refused(format!(
                "`main.{t}` is a virtual table in SQLite"
            ))),
            Some(TableColumns::View) => Err(DbError::Refused(format!(
                "`main.{t}` is a view in SQLite, not an ordinary table"
            ))),
            None => Err(DbError::BadRow(format!(
                "SQLite drop_blockers: column metadata for table `main.{t}` was not read"
            ))),
        }
    }

    fn check(&self, index: usize, op: Inspect<'_>) -> Result<(String, BTreeSet<String>), DbError> {
        match op {
            Inspect::Table(name) => {
                let label = format!("table {}", name.shown());
                let blocking = match stored(
                    self.sources.table_source(name, At::Before(index)),
                    "table",
                    name.shown(),
                )? {
                    Some(st) => self.check_table(self.find_table(&st)?),
                    None => BTreeSet::new(),
                };
                Ok((label, blocking))
            }
            Inspect::Index(table, idx) => {
                let label = format!("index `{}` on {}", idx.shown(), table.shown());
                let blocking = match stored(
                    self.sources.table_source(table, At::Before(index)),
                    "table",
                    table.shown(),
                )? {
                    Some(st) => self.check_index(&st, self.find_table(&st)?, idx)?,
                    None => BTreeSet::new(),
                };
                Ok((label, blocking))
            }
            Inspect::Column(col_ref) => {
                let label = format!("column {}", col_ref.shown());
                let Some(st) = stored(
                    self.sources.source(col_ref, At::Before(index)),
                    "column",
                    col_ref.shown(),
                )?
                else {
                    return Ok((label, BTreeSet::new()));
                };
                let tname = self.find_table(&st.table)?;
                let col = self
                    .find_columns(&st.table.name)?
                    .iter()
                    .find(|c| ident::same(&c.name, st.name.raw()))
                    .ok_or_else(|| {
                        DbError::Refused(format!(
                            "column `{}` is not in SQLite's catalog",
                            st.shown()
                        ))
                    })?;
                Ok((label, self.check_column(tname, col)))
            }
        }
    }

    /// A rebuild writes `t` as `after` declares it, so what blocks a column's
    /// drop after it is what that table still holds, not what the stored one
    /// held less the removals the plan names: a key the file never named has
    /// no name to match (DEC-3544.2). The table's own foreign keys and its
    /// primary key are judged against `after`; the keys other tables hold to
    /// it, and the views and triggers that read it, stand whatever is written.
    fn rebuilt(&mut self, t: &str, after: &pbps_model::Table) {
        let columns = |names: &[pbps_model::ColumnName]| -> Vec<String> {
            names.iter().map(|c| folded(c.raw())).collect()
        };
        if let Some((_, list)) = self.fks.iter_mut().find(|(c, _)| ident::same(c, t)) {
            // The declared keys once, as a set, and each stored key looked up in
            // it: folding every pair would grow with the square of the keys. A
            // key that names no parent column reads as the parent's key.
            let declared: BTreeSet<ForeignKeyShape> = after
                .foreign_keys
                .values()
                .map(|declared| {
                    (
                        columns(&declared.columns),
                        folded(&declared.references_table.name),
                        (!declared.references_columns.is_empty())
                            .then(|| columns(&declared.references_columns)),
                    )
                })
                .collect();
            list.retain(|fk| {
                let to: Option<Option<Vec<String>>> = if fk.to.iter().all(Option::is_none) {
                    Some(None)
                } else {
                    fk.to
                        .iter()
                        .map(|c| c.as_deref().map(folded))
                        .collect::<Option<Vec<_>>>()
                        .map(Some)
                };
                to.is_some_and(|to| {
                    declared.contains(&(
                        fk.from.iter().map(|c| folded(c)).collect(),
                        folded(&fk.parent),
                        to,
                    ))
                })
            });
        }
        self.new_keys.insert(
            folded(t),
            after
                .primary_key
                .iter()
                .flat_map(|key| columns(&key.columns))
                .collect(),
        );
    }

    fn apply_step(&mut self, index: usize, change: &Change) {
        let stored_main = |t: &TableName| match self.sources.table_source(t, At::Before(index)) {
            Source::Stored(s) if ident::same(&s.schema, crate::validate::SCHEMA) => Some(s.name),
            Source::Stored(_) | Source::Created { .. } | Source::Retired | Source::Unavailable => {
                None
            }
        };
        if let Change::Table(TableChange::DropTable { name, .. }) = change
            && let Some(t) = stored_main(name)
        {
            self.fks.retain(|child, _| !ident::same(child, &t));
        } else if let Change::Constraint(KC::DropForeignKey { table, name }) = change
            && let Some(t) = stored_main(table)
            && let Some((_, list)) = self.fks.iter_mut().find(|(c, _)| ident::same(c, &t))
            && let Some(pos) = list.iter().position(|fk| {
                fk.name
                    .as_deref()
                    .is_some_and(|n| ident::same(n, name.raw()))
            })
        {
            list.remove(pos);
        } else if let Change::Table(TableChange::RebuildTable { name, after, .. }) = change
            && let Some(t) = stored_main(name)
        {
            self.rebuilt(&t, after);
        } else if let Change::Index(IndexChange::DropIndex { table, name }) = change
            && let Some(t) = stored_main(table)
        {
            self.dropped_indexes.insert((
                ident::fold(&t).into_owned(),
                ident::fold(name.raw()).into_owned(),
            ));
        } else if let Change::Module(m) = change {
            let update = if let MC::DropModule {
                id,
                kind: ModuleKind::View,
            } = m
            {
                Some((id.object_name(), None))
            } else if let MC::CreateModule { id, module } | MC::AlterModule { id, module, .. } = m
                && module.kind == ModuleKind::View
            {
                Some((id.object_name(), Some(module.definition.clone())))
            } else {
                None
            };
            if let Some((o, body)) = update
                && ident::same(&o.schema, crate::validate::SCHEMA)
            {
                if let Some((_, slot)) =
                    self.views.iter_mut().find(|(v, _)| ident::same(v, &o.name))
                {
                    *slot = body;
                } else if body.is_some() {
                    self.views.push((o.name, body));
                }
            }
        }
    }

    fn push_readers(&self, tname: &str, col: Option<&str>, blocking: &mut BTreeSet<String>) {
        let t = Escaped(tname);
        let what = match col {
            None => format!("table `main.{t}`"),
            Some(c) => format!("column `main.{t}.{}`", Escaped(c)),
        };
        let reads = |sql: &str| col.is_none_or(|c| sql_may_read(sql, c) || lexis::has_star(sql));
        for (v_name, body) in &self.views {
            if let Some(b) = body.as_deref()
                && sql_may_read(b, tname)
                && reads(b)
            {
                blocking.insert(format!("view `main.{}` may read {what}", Escaped(v_name)));
            }
        }
        for &(tr, sql) in &self.triggers {
            let on_t = ident::same(&tr.table, tname);
            let (tn, tt) = (Escaped(&tr.name), Escaped(&tr.table));
            if col.is_none() && on_t {
                blocking.insert(format!(
                    "trigger `main.{tn}` on table `main.{tt}` would be dropped with it by SQLite"
                ));
            } else if (on_t || sql_may_read(sql, tname)) && reads(sql) {
                blocking.insert(format!(
                    "trigger `main.{tn}` on table `main.{tt}` may read {what}"
                ));
            }
        }
    }

    fn check_table(&self, tname: &str) -> BTreeSet<String> {
        let t = Escaped(tname);
        let mut blocking = BTreeSet::new();
        for (child, list) in &self.fks {
            if ident::same(child, tname) {
                continue; // Measured: a self-referencing FK does not block DROP TABLE.
            }
            for fk in list.iter().filter(|fk| ident::same(&fk.parent, tname)) {
                blocking.insert(format!(
                    "{} references table `main.{t}`",
                    describe_fk(child, fk)
                ));
            }
        }
        self.push_readers(tname, None, &mut blocking);
        blocking
    }

    fn check_index(
        &self,
        st: &TableName,
        tname: &str,
        idx_name: &ObjectLocalName,
    ) -> Result<BTreeSet<String>, DbError> {
        let cols = self.find_columns(&st.name)?;
        let st_esc = Escaped(&st.name);
        let indexes = self
            .inv
            .indexes
            .iter()
            .find(|(k, _)| ident::same(k, &st.name))
            .map(|(_, v)| v.as_slice())
            .ok_or_else(|| {
                DbError::BadRow(format!(
                    "SQLite drop_blockers: index metadata for table `main.{st_esc}` was not read"
                ))
            })?;
        let ix = indexes
            .iter()
            .find(|ix| ident::same(&ix.name, idx_name.raw()))
            .ok_or_else(|| {
                DbError::Refused(format!(
                    "index `main.{}` on table `{}` is not in SQLite's catalog",
                    idx_name.shown(),
                    st.shown()
                ))
            })?;
        let (ixn, t) = (Escaped(&ix.name), Escaped(tname));
        let mut blocking = BTreeSet::new();
        if ix.origin != "c" {
            blocking.insert(format!("index `main.{ixn}` backs a PRIMARY KEY or UNIQUE constraint on `main.{t}` and cannot be dropped with DROP INDEX"));
            return Ok(blocking);
        }
        let Some(idx_key) = plain_unique_key(ix) else {
            return Ok(blocking);
        };
        let idx_cols: BTreeSet<String> = idx_key.keys().cloned().collect();
        let pk_cols: BTreeSet<String> = cols
            .iter()
            .filter(|c| c.pk > 0)
            .map(|c| ident::fold(&c.name).into_owned())
            .collect();
        let tf = ident::fold(tname);
        // A rowid primary key has no index and covers its column by itself. Any
        // other primary key is an index in this list, and covers only as a
        // sibling does, collations included: measured, a primary key of
        // another collation leaves the foreign key mismatched.
        let rowid_key = !indexes.iter().any(|o| o.origin == "pk");
        let covered = (rowid_key && pk_cols == idx_cols)
            || indexes.iter().any(|o| {
                !ident::same(&o.name, &ix.name)
                    && !self
                        .dropped_indexes
                        .contains(&(tf.as_ref().to_owned(), ident::fold(&o.name).into_owned()))
                    && plain_unique_key(o).is_some_and(|k| k == idx_key)
            });
        if covered {
            return Ok(blocking);
        }
        for (child, list) in &self.fks {
            for fk in list.iter().filter(|fk| ident::same(&fk.parent, tname)) {
                let fk_cols: Option<BTreeSet<String>> = fk
                    .to
                    .iter()
                    .map(|c| c.as_deref().map(|n| ident::fold(n).into_owned()))
                    .collect();
                if fk_cols.is_some_and(|c| c.len() == fk.to.len() && c == idx_cols) {
                    let d = describe_fk(child, fk);
                    blocking.insert(format!("{d} relies on unique index `main.{ixn}` on `main.{t}` (dropping it would leave a foreign key mismatch)"));
                }
            }
        }
        Ok(blocking)
    }

    fn check_column(&self, tname: &str, col: &ColumnEntry) -> BTreeSet<String> {
        let (cname, t, c) = (col.name.as_str(), Escaped(tname), Escaped(&col.name));
        let mut blocking = BTreeSet::new();
        let still_in_the_key = self
            .new_keys
            .get(ident::fold(tname).as_ref())
            .is_none_or(|columns| columns.contains(ident::fold(cname).as_ref()));
        if col.pk > 0 && still_in_the_key {
            blocking.insert(format!(
                "primary key on table `main.{t}` includes column `{c}`"
            ));
        }
        for (child, list) in &self.fks {
            for fk in list {
                let d = describe_fk(child, fk);
                if ident::same(child, tname) && fk.from.iter().any(|col| ident::same(col, cname)) {
                    blocking.insert(format!("{d} references column `{c}`"));
                }
                if ident::same(&fk.parent, tname)
                    && (fk
                        .to
                        .iter()
                        .any(|to| to.as_deref().is_some_and(|n| ident::same(n, cname)))
                        || (col.pk > 0 && fk.to.iter().all(Option::is_none)))
                {
                    blocking.insert(format!("{d} references column `main.{t}.{c}`"));
                }
            }
        }
        self.push_readers(tname, Some(cname), &mut blocking);
        blocking
    }
}
