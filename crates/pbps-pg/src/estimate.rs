//! How expensive a change is, which is a different question from how dangerous
//! it is ([ADR-0012](../docs/ADR-0012-postgres-type-catalogue.md) §3–§4,
//! SPEC 14.1's P1 row).
//!
//! # Why this is not part of the risk class
//!
//! `TypeChangeRisk` answers "can this change fail or lose data at all", and it
//! answers it correctly. It says `integer -> bigint` is `Safe`, and it is:
//! nothing is lost and nothing can fail. **Measured**, that same change rewrites
//! a million-row table in 410ms against 0.662ms for one that does not, under a
//! lock that blocks readers — so the gate waves a total outage through with no
//! approval at all, and is right to by its own rule.
//!
//! The tempting fix is to call the rewrite `Narrowing`. ADR-0012 §3 rules it
//! out twice over: it lies about what the class means, teaching a reviewer that
//! the classes do not say what they say; and it breaks the class's own
//! criterion, which is deliberately data-independent, because a rewrite's cost
//! is entirely a function of how many rows there are. So cost lives here, on
//! its own axis, and **an estimate never loosens a gate and never reclassifies
//! anything**. There is nothing in this module a risk class can read.
//!
//! # Three facts, and what each is worth
//!
//! - **[`Rewrite`]** — whether the table is rebuilt. Exact, because it is the
//!   engine's own answer: `pg_class.relfilenode` either side of the statement.
//! - **[`Reads`]** — whether every row is read even so. `relfilenode` says
//!   nothing about this, which is the limit ADR-0012 states in as many words,
//!   and it matters: **measured**, `SET NOT NULL` rewrites nothing and reads all
//!   100,000 rows of the table, while `varchar(10) -> varchar(20)` rewrites
//!   nothing and reads **none** of them. Read as one fact those two are the same
//!   change, and one of them is free.
//! - **[`Lock`]** — measured rather than recalled, and in the engine's own
//!   words so an operator can match it against `pg_locks`.
//!
//! # `unknown` is an answer here
//!
//! ADR-0012 §4 measured three places where the same declared change costs
//! differently, and the conclusion it draws is the rule this module is built
//! on: **an estimate that guesses *cheap* is worse than one that admits it does
//! not know.** So a default expression this tool does not parse is
//! [`Rewrite::Unknown`] and never "free", a `timestamp` gaining a time zone is
//! unknown because the applying session's `TimeZone` decides it, and the three
//! shapes ADR-0012 records as unmeasured — a partitioned table, an inheritance
//! parent, and a type change on an indexed column — take the answer back to
//! unknown when [`against`] finds one, whatever the static half said.
//!
//! # Two halves, and one entry point
//!
//! [`estimates`] answers from the plan alone and is the whole public surface;
//! [`against`] fills in what only a connection knows. They are separate because
//! the first is a pure function and the second is the one that can be wrong
//! about which database it is looking at.
//!
//! A plan is what [`estimates`] takes, never a single change, and that is
//! deliberate: a table this plan renames is described by its new name and has
//! to be *measured* under the one the catalog still has, and only something
//! holding the whole plan can know the difference (DECISIONS 409).

use std::collections::{BTreeMap, BTreeSet};

use pbps_db::{Conn, DbError};
use pbps_model::ColumnChange;
use pbps_model::ConstraintChange;
use pbps_model::IndexChange;
use pbps_model::PartitionChange;
use pbps_model::TableChange;
use pbps_model::TablePropertyChange;
use pbps_model::{Change, ColumnType, Strategy, TableName};

// Preserve this engine's public entry points while sharing only the questions
// both measured implementations answer. PostgreSQL's Yes still replaces the
// table's storage; SQL Server's Yes can be an in-place row-update operation.
pub use pbps_dialect::estimate::{Reads, Rewrite};

/// The lock the statement takes on the table, in the engine's own words.
///
/// Every one measured on 18.6 by reading `pg_locks` from inside the statement's
/// own transaction, or from a second session for the concurrent build, which
/// cannot be in one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lock {
    /// Blocks readers as well as writers. Most `ALTER TABLE` subcommands.
    AccessExclusive,
    /// Blocks writers, not readers. A non-concurrent index build.
    Share,
    /// Blocks writers, not readers, and is what a foreign key takes — on the
    /// **referenced** table as well as on the one the constraint is written on.
    ShareRowExclusive,
    /// Blocks neither readers nor writers, only other schema changes. A
    /// concurrent index build.
    ShareUpdateExclusive,
}

impl std::fmt::Display for Lock {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Lock::AccessExclusive => "AccessExclusiveLock",
            Lock::Share => "ShareLock",
            Lock::ShareRowExclusive => "ShareRowExclusiveLock",
            Lock::ShareUpdateExclusive => "ShareUpdateExclusiveLock",
        })
    }
}

impl Lock {
    /// What the lock stops, for a reader who should not have to know the
    /// engine's lock table by heart.
    pub fn blocks(self) -> &'static str {
        match self {
            Lock::AccessExclusive => "reads and writes",
            Lock::Share => "writes",
            Lock::ShareRowExclusive => "writes",
            Lock::ShareUpdateExclusive => "neither reads nor writes, only other schema changes",
        }
    }
}

/// How many rows the table holds, as the catalog has it.
///
/// **Never analyzed is not empty.** Measured, `reltuples` is `-1` for a table
/// nobody has analyzed — a thousand rows in it and `relpages` still `0` — and
/// reading that as a row count says the change is free on the largest table in
/// the database.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rows {
    Estimated(i64),
    NeverAnalyzed,
}

/// What one change costs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Estimate {
    /// The change, in the operator's words.
    pub about: String,
    /// The table the statement runs on, as the **plan** names it. This is the
    /// one the operator reads, and after a rename in the same plan it is the
    /// name the table will have by the time the statement runs.
    pub table: TableName,
    /// The catalog identity, supplied only by the whole plan. A created
    /// identity has no catalog name to query, even when it reuses a name a
    /// different identity vacates (DECISIONS 478).
    source: CatalogSource,
    /// Catalog CHECKs removed before this statement, under its current table
    /// identity. A later removal cannot invalidate an earlier proof (479).
    removed_checks: BTreeSet<pbps_model::ObjectLocalName>,
    pub rewrite: Rewrite,
    pub reads: Reads,
    pub lock: Lock,
    /// Other tables this statement locks — a foreign key takes its lock on the
    /// referenced table too, which is a table nobody reading the change would
    /// think to look at.
    pub also_locks: Vec<TableName>,
    /// Filled in by [`against`], which is the only half that can know it.
    pub rows: Option<Rows>,
    /// Why [`rows`](Self::rows) is absent after [`against`] has run.
    pub rows_unknown: Option<String>,
    /// A numbering source put on the column: where it starts, by what it
    /// counts, and whether an old source's counter carries on into it, for
    /// [`against`] to say where numbering continues (DEC-1889.1).
    continues: Option<Continues>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Continues {
    start: i64,
    increment: i64,
    /// Converted from an old source counting the same way, whose counter
    /// the new one continues past.
    converted: bool,
}

/// A new table cannot carry a queryable catalog name. The column belongs to
/// the stored table, never to a caller's post-rename spelling (DECISIONS 478).
#[derive(Debug, Clone, PartialEq, Eq)]
enum CatalogSource {
    Stored {
        table: TableName,
        column: Option<pbps_model::ColumnName>,
    },
    Created,
}

impl Estimate {
    fn new(about: String, table: TableName, rewrite: Rewrite, reads: Reads, lock: Lock) -> Self {
        Self {
            about,
            source: CatalogSource::Stored {
                table: table.clone(),
                column: None,
            },
            removed_checks: BTreeSet::new(),
            table,
            rewrite,
            reads,
            lock,
            also_locks: Vec::new(),
            rows: None,
            rows_unknown: None,
            continues: None,
        }
    }

    /// Takes both answers back to unknown, with the reason.
    fn unknown(&mut self, why: &str) {
        self.rewrite = Rewrite::Unknown(why.to_owned());
        self.reads = Reads::Unknown(why.to_owned());
    }

    /// Whether this change is free of the table's size — the one thing an
    /// operator wants at a glance, and the one an estimate must not claim
    /// without knowing.
    pub fn is_cheap(&self) -> bool {
        self.rewrite == Rewrite::No && self.reads == Reads::Nothing
    }
}

/// Whether changing `from` into `to` rebuilds the table, from the typed change
/// alone.
///
/// **Measured**: a matrix of every ordered pair of the catalogue's twenty-four
/// spellings on 18.6, 219 of them accepted by the engine. Ten pairs of distinct
/// types rewrite nothing, and the rule behind them is the one this function
/// implements — the target has to impose no new constraint on the bytes already
/// stored:
///
/// ```text
/// character varying(5)  -> character varying(10)   no rewrite
/// character varying(5)  -> character varying       no rewrite
/// character varying(5)  -> text                    no rewrite
/// text                  -> character varying       no rewrite
/// numeric(10,2)         -> numeric                 no rewrite
/// numeric(10,2)         -> numeric(12,2)           no rewrite
/// timestamp             -> timestamptz             the session's TimeZone decides
/// timestamp(3)          -> timestamp(6)            no rewrite (and any temporal
///                                                  precision that holds or widens)
/// cidr                  -> inet                    no rewrite (DEC-1634.1)
/// xml                   -> text                    no rewrite
/// xml                   -> character varying       no rewrite
/// ```
///
/// and everything else rewrites, including the ones that look free:
/// `integer -> bigint`, `real -> double precision`, `character(5) ->
/// character(10)`, `jsonb -> json`, `inet -> cidr`, and `numeric(10,2) -> numeric(10,4)`, where
/// widening the *precision* is free and widening the *scale* is not. Nothing
/// about the declaration's shape suggests that asymmetry, which is the argument
/// for measuring the whole table rather than reasoning about it.
///
/// `character` is not in the free list and that is the padding: the stored value
/// is blank-padded to the declared width, so changing the width changes every
/// row.
fn rewrites(from: &ColumnType, to: &ColumnType) -> Rewrite {
    let (Ok(from), Ok(to)) = (crate::types::normalize(from), crate::types::normalize(to)) else {
        return Rewrite::Unknown("this dialect does not know one of the two types".to_owned());
    };
    if from == to {
        return Rewrite::No;
    }
    // Every element change of an array rewrites the table, the widenings a
    // scalar takes in place included: `integer[]` to `bigint[]` and
    // `character varying(10)[]` to `character varying(20)[]` both gave the
    // table a new `relfilenode` on 16 and 18 (#1167).
    if from.is_array() || to.is_array() {
        return Rewrite::Yes;
    }
    // The session's `TimeZone` decides this one — measured, no rewrite from a
    // `UTC` session and a rebuild from `America/New_York`. `emit` refuses the
    // change for a different reason (the stored instant is the session's too,
    // ADR-0012 §5), so this arm is unreachable through a plan; it is here
    // because a rewrite table with a silent hole in it is one somebody later
    // reads as a complete one.
    if crate::types::depends_on_the_session_time_zone(&from, &to) {
        return Rewrite::Unknown(
            "the applying session's TimeZone decides it: measured, no rewrite under `UTC` and a \
             full rebuild under `America/New_York`"
                .to_owned(),
        );
    }
    let unbounded_or_at_least = |a: &ColumnType, b: &ColumnType| match (arg(a, 0), arg(b, 0)) {
        (_, None) => true,
        (None, Some(_)) => false,
        (Some(x), Some(y)) => x <= y,
    };
    let free = match (from.base.as_str(), to.base.as_str()) {
        // A varying string keeps its bytes; only the declared bound moves.
        ("character varying", "character varying") => unbounded_or_at_least(&from, &to),
        ("character varying", "text") => true,
        // The engine's binary-coercible casts between the types DEC-1634.1
        // added: a `cidr` is an `inet` with its host bits clear, and an `xml`
        // is stored as the text it was written as. **Measured** on 16.15 and
        // 18.6 with `relfilenode`: `cidr -> inet`, `xml -> text` and
        // `xml -> character varying` rewrite nothing, while `xml -> character
        // varying(10)` and `xml -> character(10)` do (the length check reads
        // every row), as does `inet -> cidr`, which is a function cast. The
        // bounded form follows `character varying`'s own rule above.
        ("cidr", "inet") | ("xml", "text") => true,
        ("xml", "character varying") => arg(&to, 0).is_none(),
        // `text` is a `character varying` with no bound, so the only free way
        // back is to one that has none either.
        ("text", "character varying") => arg(&to, 0).is_none(),
        // An unbounded `numeric` constrains nothing, so anything reaches it
        // free — measured, `numeric(10,2) -> numeric` rewrites nothing while
        // `numeric -> numeric(10,2)` rebuilds the table. Otherwise the scale is
        // what decides the stored form and has to stay put, and the precision
        // is a bound on top of it that may only widen: measured,
        // `numeric(10,2) -> numeric(12,2)` is free and
        // `numeric(10,2) -> numeric(10,4)` is a rebuild.
        ("numeric", "numeric") if to.args.is_empty() => true,
        ("numeric", "numeric") => {
            arg(&from, 1).unwrap_or(0) == arg(&to, 1).unwrap_or(0)
                && unbounded_or_at_least(&from, &to)
        }
        // A temporal type keeps its stored form while its fractional-second
        // precision holds or widens, and rounds every row when it narrows.
        // Measured on 18.6 and 16.15, every ordered pair of omitted and
        // (0)..(6) for all four types, on an empty and a populated table
        // alike — 512 statements, not one exception: `relfilenode` moves
        // exactly when the precision drops. An omitted precision is the
        // engine's 6, so `timestamp -> timestamp(6)` is free both ways and
        // `timestamp -> timestamp(5)` rebuilds (#415, DEC-415.1).
        (a, b) if a == b && TEMPORAL.contains(&a) => {
            arg(&to, 0).unwrap_or(TEMPORAL_DEFAULT_PRECISION)
                >= arg(&from, 0).unwrap_or(TEMPORAL_DEFAULT_PRECISION)
        }
        _ => false,
    };
    if free { Rewrite::No } else { Rewrite::Yes }
}

/// Whether `change`, a retype or a new generation expression of a column,
/// makes the engine rebuild an index over that column, an exclusion
/// constraint's included (DEC-3286.1).
///
/// **Measured** on 16.15 and 18.6, with the exclusion's index `relfilenode`
/// before and after: every pair [`rewrites`] calls free and keeps the type's
/// operator class leaves the index file alone (`character varying(10)` to
/// `character varying(40)`, to `character varying`, to `text` and back, on both
/// a `btree_gist` and a `pg_trgm` exclusion; `numeric(10,2)` to `numeric` and to
/// `numeric(12,2)`; `timestamp(3)` to `timestamp(6)`). `cidr` to `inet` is free
/// for the table and still rebuilds a `btree_gist` exclusion, whose operator
/// class differs between the two. Any rewrite rebuilds it (`integer` to
/// `bigint`, a narrower `character varying`). A new collation or a `USING`
/// expression is taken as a rebuild, and so is a change the dialect cannot
/// judge: refusing is the safe error here.
pub fn change_rebuilds_index(change: &Change) -> bool {
    let Change::Column(ColumnChange::AlterColumnType {
        from,
        to,
        from_collation,
        to_collation,
        using,
        ..
    }) = change
    else {
        // A new generation expression recomputes the column; an enum rebuild
        // swaps its type.
        return true;
    };
    if using.is_some() || from_collation != to_collation {
        return true;
    }
    let (Ok(from_type), Ok(to_type)) = (crate::types::normalize(from), crate::types::normalize(to))
    else {
        return true;
    };
    let strings = ["character varying", "text"];
    let same_class = from_type.base == to_type.base
        || (strings.contains(&from_type.base.as_str()) && strings.contains(&to_type.base.as_str()));
    rewrites(from, to) != Rewrite::No || !same_class
}

/// The four types whose one argument is a fractional-second precision, as
/// `types::normalize` spells them.
const TEMPORAL: [&str; 4] = [
    "time without time zone",
    "time with time zone",
    "timestamp without time zone",
    "timestamp with time zone",
];

/// What the engine stores for a temporal column declared with no precision.
const TEMPORAL_DEFAULT_PRECISION: i64 = 6;

fn arg(ty: &ColumnType, i: usize) -> Option<i64> {
    match ty.args.get(i) {
        Some(pbps_model::TypeArg::Int(n)) => Some(*n),
        Some(pbps_model::TypeArg::Max | pbps_model::TypeArg::Ident(_)) | None => None,
    }
}

/// Every estimate a plan carries, each table named twice: as the plan names it
/// and as the catalog has it now.
///
/// The plan-level entry point, and the **only** one — `estimate`, the
/// single-change form, is not
/// public, because a caller mapping it over a change set would be building
/// exactly the estimate that cannot be measured. A plan may rename a table and
/// then alter one of its columns, and the `AlterColumnType` carries the
/// *declared*, post-rename table (`pbps_diff::schema_diff::order_key` gives a
/// column rename a class of its own after the table renames for the same
/// reason). Asked about that name, [`against`] finds no row and reports "this
/// database has no table by that name to measure" — a rename read as an absence,
/// which is the failure this repo has a rule about (DECISIONS 409).
///
/// Changes with no estimate are dropped rather than carried as `None`: a
/// module, a role, a grant and a row change are not about a table's stored
/// rows, and `estimate` says which.
pub fn estimates(
    names: &pbps_model::plan_names::PlanNames<'_>,
    strategy: Strategy,
) -> Vec<Estimate> {
    estimates_with(names, |_| strategy)
        .into_iter()
        .map(|(_, estimate)| estimate)
        .collect()
}

/// Estimate the strategy each planned statement will actually use. Indices
/// refer to the original change set: unmeasured changes must not shift the
/// reported cost onto another statement (DECISIONS 430).
pub fn planned_estimates(names: &pbps_model::plan_names::PlanNames<'_>) -> Vec<(usize, Estimate)> {
    estimates_with(names, |p| p.strategy)
}

fn estimates_with(
    names: &pbps_model::plan_names::PlanNames<'_>,
    strategy: impl Fn(&pbps_model::PlannedChange) -> Strategy,
) -> Vec<(usize, Estimate)> {
    use pbps_model::plan_names::{At, Holder};
    let mut removed_checks: BTreeMap<TableName, BTreeSet<pbps_model::ObjectLocalName>> =
        BTreeMap::new();
    names
        .changes()
        .iter()
        .enumerate()
        .filter_map(|(index, p)| {
            // Unlike catalog spellings, CHECK lifetime depends on the prefix
            // already executed. Carry that prefix through a table rename;
            // a new identity reusing its name starts with no removed checks.
            if let Change::Table(TableChange::RenameTable { from, to, .. }) = &p.change
                && let Some(checks) = removed_checks.remove(from)
            {
                removed_checks.insert(to.clone(), checks);
            }
            if let Change::Table(TableChange::CreateTable { name, .. }) = &p.change {
                removed_checks.remove(name);
            }
            if let Change::Constraint(ConstraintChange::DropCheck { table, name }) = &p.change {
                removed_checks
                    .entry(table.clone())
                    .or_default()
                    .insert(name.clone());
            }
            let mut e = estimate(&p.change, strategy(p))?;
            e.removed_checks = removed_checks.get(&e.table).cloned().unwrap_or_default();
            e.source = match names.holder(&e.table, At::Before(index)) {
                Holder::Tracked(uid) => {
                    names
                        .table_at(uid, At::Start)
                        .map_or(CatalogSource::Created, |table| CatalogSource::Stored {
                            table: table.clone(),
                            column: None,
                        })
                }
                Holder::Unmanaged => e.source,
                Holder::Vacant => CatalogSource::Created,
            };
            // A partition created under a parent this plan creates locks
            // nothing anyone holds (#1171).
            if matches!(p.change, Change::Table(TableChange::CreateTable { .. }))
                && e.source == CatalogSource::Created
            {
                return None;
            }
            if let CatalogSource::Stored {
                column: stored_column,
                ..
            } = &mut e.source
                && let Change::Column(ColumnChange::AlterColumnType { uid, column, .. })
                | Change::Column(ColumnChange::AlterColumnNullability { uid, column, .. })
                | Change::Column(ColumnChange::AlterColumnNumbering { uid, column, .. }) =
                    &p.change
            {
                // Preserve the first spelling even when ordinary ownership
                // begins at DETACH. Managed scope starting later does not
                // mean the physical column was created by this plan.
                *stored_column = names
                    .column_first(uid)
                    .map(|(_, name)| name.to_owned())
                    .or_else(|| Some(column.name.clone()));
            }
            Some((index, e))
        })
        .collect()
}

/// What this change costs, from the typed change alone — SPEC §7.2 is untouched
/// because not one row of data is read to answer it.
///
/// `None` where the change is not about a table's stored rows: a module, a
/// role, a grant, a data mode. A row change is `None` too, and deliberately: an
/// `INSERT` of one declared row costs what one row costs, and putting it beside
/// a rebuild of the whole table would bury the number that matters.
pub(crate) fn estimate(change: &Change, strategy: Strategy) -> Option<Estimate> {
    let e = |about: String, table: &TableName, rewrite, reads, lock| {
        Some(Estimate::new(about, table.clone(), rewrite, reads, lock))
    };
    match change {
        Change::Partition(PartitionChange::RebuildPartitionedTable(_))
        | Change::Index(IndexChange::BuildPartitionedIndex(_))
        | Change::Partition(PartitionChange::CopyTableRows(_))
        | Change::Partition(PartitionChange::AnalyzeTableTree(_))
        // SQLite's, which this engine's emitter refuses.
        | Change::Table(TableChange::EditStoredTypes { .. })
        | Change::Table(TableChange::RebuildTable { .. }) => None,
        Change::Column(ColumnChange::AlterColumnType {
            column,
            from,
            to,
            from_nullable,
            to_nullable,
            ..
        }) => {
            let rewrite = rewrites(from, to);
            // The emitter folds SET NOT NULL into this ALTER TABLE. Its scan
            // remains even when widening the type alone rebuilds nothing;
            // the connected half can still find a surviving CHECK proof (479).
            let reads = if *from_nullable && !*to_nullable {
                Reads::EveryRow
            } else {
                match &rewrite {
                    Rewrite::Yes => Reads::EveryRow,
                    Rewrite::No => Reads::Nothing,
                    Rewrite::Unknown(why) => Reads::Unknown(why.clone()),
                }
            };
            e(
                format!(
                    "changing {column} to {to}",
                    column = column.shown(),
                    to = to.shown(),
                ),
                &column.table,
                rewrite,
                reads,
                Lock::AccessExclusive,
            )
        }

        // A rewrite of the table and its indexes under `AccessExclusiveLock`,
        // in either direction (measured on 16 and 18, #1443).
        Change::TableProperty(TablePropertyChange::SetTablePersistence {
            table, unlogged, ..
        }) => e(
            format!(
                "switching {table} to {}",
                if *unlogged { "unlogged" } else { "logged" },
                table = table.shown()
            ),
            table,
            Rewrite::Yes,
            Reads::EveryRow,
            Lock::AccessExclusive,
        ),

        // In place, on the index alone (measured on 16 and 18): nothing is
        // rebuilt or read, and the lock is the method's, or the strongest of
        // the parameters' own. A B-tree's parameters take
        // `ShareUpdateExclusiveLock`; a GIN index's take `AccessExclusiveLock`,
        // which holds every write to the table, since each writes the index,
        // until it commits (#1442). GiST's `buffering` takes it and its
        // `fillfactor` does not (DEC-2448.2).
        Change::Index(IndexChange::SetIndexStorageParameters {
            table,
            target,
            method,
            set,
            reset,
        }) => {
            let of = match target {
                pbps_model::IndexPart::PrimaryKey => "the primary key's index".to_owned(),
                pbps_model::IndexPart::Unique(n) | pbps_model::IndexPart::Index(n) => {
                    format!("index {n}", n = n.shown(),)
                }
                pbps_model::IndexPart::Exclusion(n) => {
                    format!("exclusion constraint {n}", n = n.shown())
                }
            };
            e(
                format!(
                    "setting storage parameters of {of} on {table}",
                    table = table.shown()
                ),
                table,
                Rewrite::No,
                Reads::Nothing,
                match method
                    .policy()
                    .lock_of(set.keys().chain(reset.iter()).map(String::as_str))
                {
                    pbps_model::storage::IndexLock::ShareUpdateExclusive => {
                        Lock::ShareUpdateExclusive
                    }
                    pbps_model::storage::IndexLock::AccessExclusive => Lock::AccessExclusive,
                },
            )
        }

        // Nothing is rebuilt or read; the lock is the strongest any of its
        // parameters takes, measured on 16 and 18: `user_catalog_table`,
        // set or reset, takes `AccessExclusiveLock`, every other listed
        // parameter `ShareUpdateExclusiveLock` (#1477 review).
        Change::TableProperty(TablePropertyChange::SetStorageParameters {
            table,
            set,
            reset,
            ..
        }) => {
            let catalog =
                set.contains_key("user_catalog_table") || reset.contains("user_catalog_table");
            e(
                format!(
                    "setting storage parameters of {table}",
                    table = table.shown()
                ),
                table,
                Rewrite::No,
                Reads::Nothing,
                if catalog {
                    Lock::AccessExclusive
                } else {
                    Lock::ShareUpdateExclusive
                },
            )
        }

        // Every form, `DEFAULT` included, takes `AccessExclusiveLock` and
        // reads no row: `USING INDEX` validates the index from the catalog.
        // Measured on 16 and 18 against a 473 MB table, each form ran in
        // about a millisecond and left `seq_scan` unchanged (#1478).
        Change::TableProperty(TablePropertyChange::SetReplicaIdentity { table, .. }) => e(
            format!(
                "setting the replica identity of {table}",
                table = table.shown()
            ),
            table,
            Rewrite::No,
            Reads::Nothing,
            Lock::AccessExclusive,
        ),

        // The case ADR-0012's Limits name outright: nothing is rebuilt and
        // every row is read anyway. Measured, 100,000 of them.
        Change::Column(ColumnChange::AlterColumnNullability {
            column,
            to_nullable,
            ..
        }) => e(
            format!(
                "making {column} {}",
                if *to_nullable { "nullable" } else { "NOT NULL" },
                column = column.shown()
            ),
            &column.table,
            Rewrite::No,
            if *to_nullable {
                // Relaxing asks nothing of the rows already there.
                Reads::Nothing
            } else {
                Reads::EveryRow
            },
            Lock::AccessExclusive,
        ),

        Change::Column(ColumnChange::AddColumn {
            table,
            name,
            column,
            ..
        }) => {
            let about = format!("adding the column {}", table.column(name).shown());
            if column.ty.type_ref().is_some() {
                let mut estimate = Estimate::new(
                    about,
                    table.clone(),
                    Rewrite::No,
                    Reads::Nothing,
                    Lock::AccessExclusive,
                );
                estimate.unknown("a referenced domain's CHECK or DEFAULT can read every row and force a rewrite, even without a column DEFAULT");
                return Some(estimate);
            }
            // Measured, `ADD COLUMN d integer DEFAULT 7` rewrites nothing and
            // reads nothing, and `ADD COLUMN d uuid DEFAULT gen_random_uuid()`
            // rebuilds the table. Both are one `AddColumn` carrying a default,
            // and only the expression tells them apart — which this tool does
            // not parse (SPEC §8.2). So a default that is not a literal is
            // `unknown`, never free: ADR-0012 §4 rules out the guess by name.
            match &column.value_source {
                // Both sources populate every existing row. A stored generated
                // ADD rewrites even when nullable, measured on PG16 and PG18.
                // A `serial`'s `nextval` default is volatile, and numbers
                // every row the same way (#1631).
                pbps_model::ValueSource::Identity(_)
                | pbps_model::ValueSource::Sequence(_)
                | pbps_model::ValueSource::Generated(_) => e(
                    about,
                    table,
                    Rewrite::Yes,
                    Reads::EveryRow,
                    Lock::AccessExclusive,
                ),
                pbps_model::ValueSource::Default(default)
                    if !crate::rows::is_constant(default.trim()) =>
                {
                    let mut estimate = Estimate::new(
                        about,
                        table.clone(),
                        Rewrite::No,
                        Reads::Nothing,
                        Lock::AccessExclusive,
                    );
                    estimate.unknown(
                        "the new column's default is an expression this tool does not parse, and \
                         whether it rebuilds the table depends on the expression's volatility: \
                         measured, a literal default rebuilds nothing and \
                         `DEFAULT gen_random_uuid()` rebuilds every row",
                    );
                    Some(estimate)
                }
                pbps_model::ValueSource::None | pbps_model::ValueSource::Default(_) => e(
                    about,
                    table,
                    Rewrite::No,
                    Reads::Nothing,
                    Lock::AccessExclusive,
                ),
            }
        }

        // Measured: no rewrite, nothing read — and **the space is not
        // reclaimed** (ADR-0012 §6). "The drop was cheap" and "the table got
        // smaller" are different claims, and an estimate that ran them together
        // would be wrong in the direction that surprises an operator.
        Change::Column(ColumnChange::DropColumn { column, .. }) => e(
            format!(
                "dropping {column}, which does not reclaim its space",
                column = column.shown()
            ),
            &column.table,
            Rewrite::No,
            Reads::Nothing,
            Lock::AccessExclusive,
        ),

        // Left `NOT VALID` by `revalidate: skip`, the check reads no row
        // (#2563 slice 3); otherwise it reads them all.
        Change::Constraint(ConstraintChange::AddCheck { table, name, .. }) => e(
            format!("adding the check {name}", name = name.shown(),),
            table,
            Rewrite::No,
            if strategy.revalidate == pbps_model::Revalidate::Skip {
                Reads::Nothing
            } else {
                Reads::EveryRow
            },
            Lock::AccessExclusive,
        ),

        Change::Constraint(ConstraintChange::AddUnique { table, name, .. }) => e(
            format!("adding the unique constraint {name}", name = name.shown(),),
            table,
            Rewrite::No,
            Reads::EveryRow,
            Lock::AccessExclusive,
        ),

        // Measured on 16.15 and 18.6: the constraint takes `AccessExclusive`
        // (with `ShareRowExclusive` and `Share`) on the table, so reads wait
        // too, and the build checks every row the table holds; the engine has
        // no `NOT VALID` for it (DEC-2448.3).
        Change::Constraint(ConstraintChange::SetExclusion {
            table,
            name,
            to: Some(_),
            ..
        }) => e(
            format!(
                "adding the exclusion constraint {name}, which builds its index and checks \
                 every existing row while reads and writes wait",
                name = name.shown(),
            ),
            table,
            Rewrite::No,
            Reads::EveryRow,
            Lock::AccessExclusive,
        ),

        Change::Constraint(ConstraintChange::SetPrimaryKey {
            table, to: Some(_), ..
        }) => e(
            "adding the primary key".to_owned(),
            table,
            Rewrite::No,
            Reads::EveryRow,
            Lock::AccessExclusive,
        ),

        // The one that names a second table. Measured, the constraint takes
        // `ShareRowExclusiveLock` on the referenced table as well as on this
        // one — so a key nobody thought of as touching the parent blocks every
        // write to it for as long as the scan takes.
        Change::Constraint(ConstraintChange::AddForeignKey {
            table,
            name,
            constraint,
        }) => {
            let mut estimate = Estimate::new(
                format!("adding the foreign key {name}", name = name.shown(),),
                table.clone(),
                Rewrite::No,
                Reads::EveryRow,
                Lock::ShareRowExclusive,
            );
            if constraint.references_table != *table {
                estimate
                    .also_locks
                    .push(constraint.references_table.clone());
            }
            Some(estimate)
        }

        Change::Index(IndexChange::AddIndex {
            table, name, index, ..
        }) => {
            // A concurrent build is the one statement here that lets writes
            // through — measured from a second session,
            // `ShareUpdateExclusiveLock` against the plain build's `ShareLock`.
            // It reads every row twice rather than once, which is the trade it
            // makes.
            //
            // Asked of the emitter rather than worked out again. `online` is a
            // request and not an answer: this dialect drops it for a filtered
            // index, because a concurrent build cannot share a batch with the
            // path a filter binds under (DECISIONS 262). An estimate that
            // decided for itself would name the lighter lock for a plan that
            // takes the heavier one, which is the direction that surprises an
            // operator.
            e(
                format!(
                    "building the index {name}{guidance}",
                    name = name.shown(),
                    guidance = if index.filter.is_some() {
                        "; this partial index holds a write-blocking lock while it builds: its \
                         filter requires a pinned search_path, which cannot share a batch with \
                         CONCURRENTLY (decision 262)"
                    } else {
                        ""
                    },
                ),
                table,
                Rewrite::No,
                Reads::EveryRow,
                if crate::emit::built_concurrently(index, strategy) {
                    Lock::ShareUpdateExclusive
                } else {
                    Lock::Share
                },
            )
        }

        // Catalog-only, measured: a default is a property of the column here
        // and existing rows keep whatever they hold.
        Change::Column(ColumnChange::AlterColumnDefault { column, .. }) => e(
            format!("changing the default of {column}", column = column.shown()),
            &column.table,
            Rewrite::No,
            Reads::Nothing,
            Lock::AccessExclusive,
        ),

        // The same two statements on a partition alone (#1581): a default
        // is catalog-only, and a NOT NULL reads the partition's rows.
        Change::Partition(PartitionChange::SetPartitionDefault { table, column, .. }) => e(
            format!("changing the default of {}", table.column(column).shown()),
            table,
            Rewrite::No,
            Reads::Nothing,
            Lock::AccessExclusive,
        ),
        Change::Partition(PartitionChange::SetPartitionNotNull {
            table,
            column,
            not_null,
            ..
        }) => e(
            format!(
                "making {} {}",
                table.column(column).shown(),
                if *not_null { "NOT NULL" } else { "nullable" }
            ),
            table,
            Rewrite::No,
            if *not_null {
                Reads::EveryRow
            } else {
                Reads::Nothing
            },
            Lock::AccessExclusive,
        ),

        // Measured on 17.11 and 18.6: `SET EXPRESSION` recomputes every row
        // and rewrites the table under `ACCESS EXCLUSIVE`, rebuilding its
        // indexes (DEC-1168.1).
        Change::Column(ColumnChange::AlterColumnExpression { column, .. }) => e(
            format!(
                "recomputing the generated column {column}",
                column = column.shown()
            ),
            &column.table,
            Rewrite::Yes,
            Reads::EveryRow,
            Lock::AccessExclusive,
        ),

        // A sequence retuned is the sequence's own change, and reads and
        // locks no row of the table. Anything else is an `ALTER TABLE`, and
        // a source put on the column reads its greatest value (its least,
        // counting down) under that lock, to continue past it (DEC-1889.1):
        // one index probe where an index leads with the column, every row
        // where none does, which only the catalog can say.
        Change::Column(ColumnChange::AlterColumnNumbering {
            from: pbps_model::ValueSource::Sequence(_),
            to: pbps_model::ValueSource::Sequence(_),
            ..
        }) => None,
        Change::Column(ColumnChange::AlterColumnNumbering {
            column, from, to, ..
        }) => {
            let installed = pbps_model::NumberingKind::installed(from, to);
            let mut estimate = e(
                format!("changing how {column} is numbered", column = column.shown()),
                &column.table,
                Rewrite::No,
                if installed {
                    Reads::Unknown(format!(
                        "the greatest value of {column}: one index probe where an index leads \
                         with it, every row where none does",
                        column = column.shown()
                    ))
                } else {
                    Reads::Nothing
                },
                Lock::AccessExclusive,
            )?;
            let (start, increment) = match to {
                pbps_model::ValueSource::Identity(id) => (id.seed, id.increment),
                pbps_model::ValueSource::Sequence(sequence) => (sequence.start, sequence.increment),
                pbps_model::ValueSource::None
                | pbps_model::ValueSource::Default(_)
                | pbps_model::ValueSource::Generated(_) => (0, 0),
            };
            if installed {
                estimate.continues = Some(Continues {
                    start,
                    increment,
                    // Only an old source counting the same way, as the
                    // emitter carries it (#1930 review).
                    converted: match from {
                        pbps_model::ValueSource::Identity(id) => {
                            (id.increment < 0) == (increment < 0)
                        }
                        pbps_model::ValueSource::Sequence(sequence) => {
                            (sequence.increment < 0) == (increment < 0)
                        }
                        pbps_model::ValueSource::None
                        | pbps_model::ValueSource::Default(_)
                        | pbps_model::ValueSource::Generated(_) => false,
                    },
                });
            }
            Some(estimate)
        }

        Change::Column(ColumnChange::RenameColumn { table, from, .. }) => e(
            format!("renaming {}", table.column(from).shown()),
            table,
            Rewrite::No,
            Reads::Nothing,
            Lock::AccessExclusive,
        ),
        Change::Table(TableChange::RenameTable { from, .. }) => e(
            format!("renaming the table {from}", from = from.shown()),
            from,
            Rewrite::No,
            Reads::Nothing,
            Lock::AccessExclusive,
        ),

        // A partition is about its parent's rows (#1171, DEC-1171.1):
        // measured on 16 and 18, creating one locks the parent and scans its
        // DEFAULT partition, if it has one, for rows in the new range; the
        // detach that drops one locks the parent and checks each table with a
        // foreign key to it for rows that reference the partition.
        // Beside a standing DEFAULT partition, the DEFAULT is what is held
        // and read (#1547, DEC-1547.1): measured on 16 and 18, its rows in the
        // range are moved out under SHARE, and the attach then holds it
        // exclusively and scans what is left, while the parent takes a lock
        // only other schema changes wait on.
        Change::Table(TableChange::CreateTable {
            name,
            table,
            beside_default: Some(default),
            ..
        }) => table.partition_of.as_ref().and_then(|of| {
            e(
                format!(
                    "creating the partition {name} of {} by moving the rows of its range out of \
                     the DEFAULT partition {default} and attaching it",
                    of.parent.shown(),
                    name = name.shown(),
                    default = default.shown()
                ),
                default,
                Rewrite::No,
                Reads::EveryRow,
                Lock::AccessExclusive,
            )
        }),
        Change::Table(TableChange::CreateTable { name, table, .. }) => {
            table.partition_of.as_ref().and_then(|of| {
                e(
                format!(
                    "creating the partition {name} of {}",
                    of.parent.shown(),
                    name = name.shown()
                ),
                &of.parent,
                Rewrite::No,
                Reads::Unknown(
                    "the parent's DEFAULT partition, if it has one, is scanned for rows inside \
                     the new range"
                        .into(),
                ),
                Lock::AccessExclusive,
            )
            })
        }
        Change::Partition(PartitionChange::DetachPartition { table, parent, .. }) => e(
            format!(
                "detaching the partition {table} from {parent}",
                table = table.shown(),
                parent = parent.shown()
            ),
            parent,
            Rewrite::No,
            Reads::Unknown(
                "each table with a foreign key to the parent is checked for rows that \
                 reference the partition"
                    .into(),
            ),
            Lock::AccessExclusive,
        ),
        // As the DEFAULT partition, the table alone is scanned, for rows
        // another partition takes, and no other partition is read or locked;
        // the parent takes the same lock (#1639, measured on 16 and 18).
        Change::Partition(PartitionChange::AttachPartition {
            table,
            parent,
            bound: pbps_model::PartitionBound::Default,
            ..
        }) => e(
            format!(
                "attaching {table} to {parent} as its DEFAULT partition",
                table = table.shown(),
                parent = parent.shown()
            ),
            table,
            Rewrite::No,
            Reads::EveryRow,
            Lock::AccessExclusive,
        ),
        // The engine scans every row of the table for the range, and builds
        // or checks each of the parent's keys and foreign keys over it,
        // holding it exclusively; the parent takes a lock only other schema
        // changes wait on, and its DEFAULT partition is scanned too.
        // Measured on 16 and 18 (#1545).
        Change::Partition(PartitionChange::AttachPartition { table, parent, .. }) => e(
            format!(
                "attaching {table} to {parent} as a partition; the parent's DEFAULT partition, if \
                 it has one, is scanned for rows inside the range as well",
                table = table.shown(),
                parent = parent.shown()
            ),
            table,
            Rewrite::No,
            Reads::EveryRow,
            Lock::AccessExclusive,
        ),
        Change::Table(TableChange::DropTable {
            name,
            detach_from: Some(parent),
            ..
        }) => e(
            format!(
                "detaching and dropping the partition {name} of {parent}",
                name = name.shown(),
                parent = parent.shown()
            ),
            parent,
            Rewrite::No,
            Reads::Unknown(
                "each table with a foreign key to the parent is checked for rows that \
                 reference the partition"
                    .into(),
            ),
            Lock::AccessExclusive,
        ),

        // Not about a table's stored rows, or not about a size at all.
        Change::Table(TableChange::DropTable {
            detach_from: None, ..
        })
        | Change::Policy(_)
        | Change::Column(ColumnChange::SetColumnDeprecated { .. })
        | Change::TableProperty(TablePropertyChange::SetComment { .. })
        | Change::Constraint(ConstraintChange::SetPrimaryKey { to: None, .. })
        | Change::Constraint(ConstraintChange::SetExclusion { to: None, .. })
        | Change::Constraint(ConstraintChange::DropUnique { .. })
        | Change::Constraint(ConstraintChange::DropForeignKey { .. })
        | Change::Constraint(ConstraintChange::DropCheck { .. })
        | Change::Index(IndexChange::DropIndex { .. })
        | Change::Column(ColumnChange::AddComputedColumn { .. })
        | Change::Column(ColumnChange::DropComputedColumn { .. })
        | Change::Module(_)
        | Change::Row(_)
        | Change::TypeValue(_)
        | Change::Role(_)
        | Change::Type(_)
        | Change::Search(_)
        | Change::Extension(_)
        | Change::Permission(_) => None,
    }
}

/// What the table is, which decides whether the static answer survives contact
/// with it, and how many rows it holds.
///
/// The three shapes are the ones ADR-0012's Limits name as **not measured**, and
/// each can change the answer: a partitioned table, an inheritance parent, and
/// a type change on a column an index is built over. Where one is found the
/// estimate goes back to `unknown` with the reason, whatever the static half
/// said — an estimate that was measured on ordinary tables and is quoted about
/// a partitioned one is worse than no estimate, because the number carries the
/// authority of the measurement it did not come from.
///
/// `indkey` omits expression and predicate references. Keep it beside the
/// dependency query: primary/unique indexes depend on their constraint, not
/// directly on its columns (measured on PostgreSQL 16 and 18).
const SHAPE: &str = "\
SELECT c.relkind::text AS relkind,
       c.relhassubclass AS inherited,
       (SELECT pg_catalog.count(*) FROM pg_catalog.pg_inherits h
         WHERE h.inhparent = c.oid)::int8 AS partitions,
       c.reltuples::int8 AS reltuples,
       EXISTS (SELECT 1 FROM pg_catalog.pg_index i
                WHERE i.indrelid = c.oid
                  AND ($2 <> '' AND EXISTS (SELECT 1 FROM pg_catalog.pg_attribute a
                        WHERE a.attrelid = c.oid AND a.attname = $2
                          AND NOT a.attisdropped
                          AND (a.attnum = ANY (i.indkey::int2[])
                               OR EXISTS (SELECT 1 FROM pg_catalog.pg_depend d
                                           WHERE d.classid = 'pg_catalog.pg_class'::regclass
                                             AND d.objid = i.indexrelid
                                             AND d.refclassid = 'pg_catalog.pg_class'::regclass
                                             AND d.refobjid = c.oid
                                             AND d.refobjsubid = a.attnum))))) AS column_is_indexed,
       (SELECT k.conname::text FROM pg_catalog.pg_constraint k
         WHERE k.conrelid = c.oid AND k.contype = 'c' AND k.convalidated
           AND k.conname::text NOT IN
               (SELECT pg_catalog.jsonb_array_elements_text($3::text::jsonb))
           AND EXISTS (SELECT 1 FROM pg_catalog.pg_attribute a
                        WHERE a.attrelid = c.oid AND a.attname = $2
                          AND NOT a.attisdropped AND a.attnum = ANY (k.conkey))
         ORDER BY k.conname LIMIT 1) AS validated_column_check
  FROM pg_catalog.pg_class c
 WHERE c.oid = pg_catalog.to_regclass($1)";

/// Fills in what only a connection knows, and takes the answer back where the
/// table is a shape ADR-0012 did not measure.
///
/// The estimate owns the stored table and column names. An indexed type
/// change may rebuild the index too; a validated check on a tightened column
/// may avoid a scan, but parsing its expression would violate SPEC §8.2.
pub async fn against(conn: &mut Conn, estimate: &mut Estimate) -> Result<(), DbError> {
    continues_at(conn, estimate).await?;
    let CatalogSource::Stored { table, column } = &estimate.source else {
        // The plan may insert rows before this statement, so a new identity
        // has no measured row count, not an assumed zero. Never ask a current
        // object that merely shares its future name (DECISIONS 478).
        estimate.rows = None;
        estimate.rows_unknown = Some(
            "this plan creates this table, so the database has no row count for it yet".to_owned(),
        );
        return Ok(());
    };
    let has_column = column.is_some();
    // JSON preserves every legal constraint spelling without inventing a
    // delimiter or interpolating identifiers into the catalog query.
    let removed_checks = serde_json::to_string(&estimate.removed_checks)
        .expect("constraint names serialize as JSON");
    let relation = match crate::emit::qualified(table) {
        Ok(name) => name,
        // A name this dialect cannot write is not a table with no rows in it.
        Err(_) => {
            estimate.unknown("this table's name cannot be written as an identifier");
            return Ok(());
        }
    };
    let rows = conn
        .query_with(
            SHAPE,
            &[
                relation.as_str().into(),
                column
                    .as_ref()
                    .map(pbps_model::ColumnName::raw)
                    .unwrap_or_default()
                    .into(),
                removed_checks.as_str().into(),
            ],
        )
        .await?;
    let Some(row) = rows.first() else {
        let why = "this database has no table by that name to measure";
        estimate.rows_unknown = Some(why.to_owned());
        estimate.unknown(why);
        return Ok(());
    };
    estimate.rows_unknown = None;
    estimate.rows = Some(match row.try_get::<i64>("reltuples")?.unwrap_or(-1) {
        -1 => Rows::NeverAnalyzed,
        n => Rows::Estimated(n),
    });
    // The statement recurses into every partition under the same lock,
    // measured on 16 and 18 (#1687), which is the part of the cost a reader
    // of the parent's change would not think to count.
    if row.try_get::<&str>("relkind")?.unwrap_or_default() == "p" {
        let partitions = row.try_get::<i64>("partitions")?.unwrap_or(0);
        estimate.unknown(&format!(
            "this is a partitioned table: the statement recurses into its {partitions} \
             partition(s) and takes {} on each, and ADR-0012 records that partitioned tables \
             were not measured",
            estimate.lock
        ));
        return Ok(());
    }
    if row.try_get::<bool>("inherited")?.unwrap_or(false) {
        estimate.unknown(
            "other tables inherit from this one, and ADR-0012 records that inheritance was not \
             measured",
        );
        return Ok(());
    }
    // Only where the change was going to rebuild the table anyway: that is
    // what drags the index along with it. A change already answered `unknown`
    // keeps the reason it was given, which is more specific than this one.
    if has_column
        && estimate.rewrite == Rewrite::Yes
        && row.try_get::<bool>("column_is_indexed")?.unwrap_or(false)
    {
        estimate.unknown(
            "an index is built over the column this change retypes, so the index is rebuilt with \
             it, and ADR-0012 records that this was not measured",
        );
    }
    // Of column type/nullability changes, only tightening nullability reads
    // every row without a rewrite. A validated check is a possible proof, not
    // one we can interpret: keep the known rewrite and lock answers intact.
    if has_column
        && estimate.rewrite == Rewrite::No
        && estimate.reads == Reads::EveryRow
        && let Some(name) = row.try_get::<&str>("validated_column_check")?
    {
        estimate.reads = Reads::Unknown(format!(
            "validated check constraint {name} refers to this column; the engine may use it \
             to skip the NOT NULL scan, but this tool does not parse its expression"
        ));
    }
    Ok(())
}

/// Where a numbering source put on a column continues, said in the change's
/// own words (DEC-1889.1): past the column's greatest value (least, counting
/// down) and an old source's counter, from the declared start at least, as
/// the apply's block computes it under its lock. Read here only where an
/// index leads with the column, so the read is one index probe; without one
/// it would scan every row, and the apply reads it anyway. An old counter is
/// read only where this session may read the sequence, so a refusal cannot
/// abort the read-only transaction this runs in.
async fn continues_at(conn: &mut Conn, estimate: &mut Estimate) -> Result<(), DbError> {
    let (
        Some(continues),
        CatalogSource::Stored {
            table,
            column: Some(column),
        },
    ) = (estimate.continues, &estimate.source)
    else {
        return Ok(());
    };
    let (Ok(relation), Ok(quoted)) = (crate::emit::qualified(table), crate::quote(column.raw()))
    else {
        return Ok(());
    };
    let led = conn
        .query_with(
            "SELECT EXISTS (SELECT 1 FROM pg_catalog.pg_index i
                JOIN pg_catalog.pg_attribute a ON a.attrelid OPERATOR(pg_catalog.=) i.indrelid
                 AND a.attnum OPERATOR(pg_catalog.=) i.indkey[0]
                JOIN pg_catalog.pg_class x ON x.oid OPERATOR(pg_catalog.=) i.indexrelid
                JOIN pg_catalog.pg_am m ON m.oid OPERATOR(pg_catalog.=) x.relam
               WHERE i.indrelid OPERATOR(pg_catalog.=) pg_catalog.to_regclass($1)
                 AND m.amname OPERATOR(pg_catalog.=) 'btree'
                 AND a.attname OPERATOR(pg_catalog.=) $2 AND i.indpred IS NULL
                 AND i.indisvalid) AS led",
            &[relation.as_str().into(), column.raw().into()],
        )
        .await?
        .first()
        .and_then(|row| row.try_get::<bool>("led").ok().flatten())
        .unwrap_or(false);
    if !led {
        estimate.about.push_str(&format!(
            "; no b-tree index leads with {column}, so its greatest value is read at apply, under the \
             lock, and not here, where it would scan every row",
            column = column.shown(),
        ));
        return Ok(());
    }
    let down = continues.increment < 0;
    let edge = conn
        .query(&format!(
            "SELECT pg_catalog.{}(r.{quoted})::pg_catalog.int8 AS edge FROM {relation} AS r",
            if down { "min" } else { "max" }
        ))
        .await?
        .first()
        .and_then(|row| row.try_get::<i64>("edge").ok().flatten());
    let mut counter = None;
    if continues.converted {
        let sequence = conn
            .query_with(
                "SELECT s FROM pg_catalog.pg_get_serial_sequence($1, $2) AS s
                  WHERE s IS NOT NULL AND pg_catalog.has_sequence_privilege(s, 'SELECT')",
                &[relation.as_str().into(), column.raw().into()],
            )
            .await?
            .first()
            .and_then(|row| row.try_get::<&str>("s").ok().flatten().map(str::to_owned));
        if let Some(sequence) = sequence {
            counter = conn
                .query(&format!(
                    "SELECT CASE WHEN s.is_called THEN s.last_value OPERATOR(pg_catalog.+) \
                     q.seqincrement ELSE s.last_value END AS next FROM {sequence} AS s, \
                     pg_catalog.pg_sequence AS q WHERE q.seqrelid OPERATOR(pg_catalog.=) \
                     '{}'::pg_catalog.regclass",
                    sequence.replace('\'', "''")
                ))
                .await?
                .first()
                .and_then(|row| row.try_get::<i64>("next").ok().flatten());
        }
    }
    let past = edge.map(|v| i128::from(v) + i128::from(continues.increment));
    let candidates = [
        Some(i128::from(continues.start)),
        past,
        counter.map(i128::from),
    ];
    let next = if down {
        candidates.into_iter().flatten().min()
    } else {
        candidates.into_iter().flatten().max()
    };
    let greatest = if down { "least" } else { "greatest" };
    estimate.about.push_str(&match (edge, next) {
        (Some(edge), Some(next)) => {
            format!("; its {greatest} value is {edge} now, so numbering continues at {next}")
        }
        (None, Some(next)) => format!("; it holds no value now, so numbering starts at {next}"),
        (_, None) => String::new(),
    });
    if continues.converted && counter.is_none() {
        estimate
            .about
            .push_str(", or past the old source's counter, which this session may not read");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use pbps_model::ChangeSet;
    use pbps_model::ColumnChange;
    use pbps_model::ConstraintChange;
    use pbps_model::IndexChange;
    use pbps_model::PartitionChange;
    use pbps_model::TableChange;
    use pbps_model::TablePropertyChange;

    mod fixture {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../pbps-dialect/tests/support/plan_ids.rs"
        ));
    }

    fn planned_estimates(changes: &ChangeSet) -> Vec<(usize, Estimate)> {
        let ids = fixture::ids(changes);
        let names = pbps_model::plan_names::PlanNames::of(&changes.changes, &ids)
            .expect("consistent estimate fixture identities");
        super::planned_estimates(&names)
    }

    fn estimates(changes: &ChangeSet, strategy: Strategy) -> Vec<Estimate> {
        let ids = fixture::ids(changes);
        let names = pbps_model::plan_names::PlanNames::of(&changes.changes, &ids)
            .expect("consistent estimate fixture identities");
        super::estimates(&names, strategy)
    }

    fn ty(s: &str) -> ColumnType {
        s.parse().expect("a type parses")
    }

    fn cref(s: &str) -> pbps_model::ColumnRef {
        s.parse().expect("a column reference")
    }

    fn tname(s: &str) -> TableName {
        s.parse().expect("a table name")
    }

    /// Every element change of an array rewrites the table, the widenings a
    /// scalar takes in place included (measured on 16 and 18, #1167); an
    /// unchanged array, under an alias, does not.
    #[test]
    fn an_array_element_change_is_a_rewrite() {
        for (from, to) in [
            ("int[]", "bigint[]"),
            ("varchar(10)[]", "varchar(20)[]"),
            ("numeric(10,2)[]", "numeric(12,2)[]"),
        ] {
            assert!(
                matches!(rewrites(&ty(from), &ty(to)), Rewrite::Yes),
                "{from} -> {to}"
            );
        }
        assert!(matches!(
            rewrites(&ty("int[]"), &ty("integer[]")),
            Rewrite::No
        ));
        // Negative: the scalar widening is still free.
        assert!(matches!(
            rewrites(&ty("varchar(10)"), &ty("varchar(20)")),
            Rewrite::No
        ));
    }

    /// A persistence switch rewrites the table, reading every row, under
    /// `AccessExclusiveLock`, in either direction (measured, #1443).
    #[test]
    fn a_persistence_switch_is_a_rewrite_under_access_exclusive() {
        for unlogged in [true, false] {
            let e = estimate(
                &Change::TableProperty(TablePropertyChange::SetTablePersistence {
                    uid: "t_000000".parse().unwrap(),
                    table: tname("app.t"),
                    unlogged,
                }),
                Strategy::default(),
            )
            .unwrap();
            assert!(matches!(e.rewrite, Rewrite::Yes) && matches!(e.reads, Reads::EveryRow));
            assert!(matches!(e.lock, Lock::AccessExclusive));
        }
    }

    /// A partition made beside a standing DEFAULT is measured on the DEFAULT,
    /// which the move reads and the attach holds; one made without is
    /// measured on its parent, which `PARTITION OF` holds (#1547).
    #[test]
    fn a_partition_beside_a_default_is_measured_on_the_default() {
        let partition = pbps_model::Table {
            partition_of: Some(pbps_model::PartitionOf {
                parent: tname("app.ev"),
                bound: pbps_model::PartitionBound::Range {
                    from: vec![pbps_model::BoundDatum::Value("2025-01-01".into())],
                    to: vec![pbps_model::BoundDatum::Value("2026-01-01".into())],
                },
                columns: Default::default(),
            }),
            ..Default::default()
        };
        let create = |beside_default| {
            estimate(
                &Change::Table(TableChange::CreateTable {
                    uid: "t_000000".parse().unwrap(),
                    name: tname("app.ev_2025"),
                    table: Box::new(partition.clone()),
                    beside_default,
                    moves_at_most: None,
                }),
                Strategy::default(),
            )
            .unwrap()
        };
        let moved = create(Some(tname("app.ev_rest")));
        assert_eq!(moved.table, tname("app.ev_rest"));
        assert!(matches!(moved.reads, Reads::EveryRow));
        assert!(matches!(moved.lock, Lock::AccessExclusive));
        // Negative: without a DEFAULT beside it, the parent is the one held.
        let plain = create(None);
        assert_eq!(plain.table, tname("app.ev"));
        assert!(
            matches!(plain.reads, Reads::Unknown(_)),
            "{:?}",
            plain.reads
        );
    }

    /// An index's parameters change in place, reading nothing; a B-tree's
    /// take `ShareUpdateExclusiveLock`, a GIN index's `AccessExclusiveLock`
    /// (measured on 16 and 18, #1442).
    #[test]
    fn an_index_parameter_change_takes_its_methods_lock() {
        let change = |method| {
            Change::Index(IndexChange::SetIndexStorageParameters {
                table: tname("app.t"),
                target: pbps_model::IndexPart::Index("ix".into()),
                method,
                set: [("fillfactor".to_owned(), "70".to_owned())].into(),
                reset: Default::default(),
            })
        };
        let e = estimate(&change(pbps_model::IndexMethod::Btree), Strategy::default()).unwrap();
        assert!(matches!(e.rewrite, Rewrite::No) && matches!(e.reads, Reads::Nothing));
        assert!(matches!(e.lock, Lock::ShareUpdateExclusive));
        let e = estimate(&change(pbps_model::IndexMethod::Gin), Strategy::default()).unwrap();
        assert!(matches!(e.lock, Lock::AccessExclusive));
        // GiST's lock is the strongest of its parameters': `fillfactor` alone
        // is the light one, `buffering` beside it is not (DEC-2448.2).
        let e = estimate(&change(pbps_model::IndexMethod::Gist), Strategy::default()).unwrap();
        assert!(matches!(e.lock, Lock::ShareUpdateExclusive));
        let mut both = change(pbps_model::IndexMethod::Gist);
        if let Change::Index(IndexChange::SetIndexStorageParameters { set, .. }) = &mut both {
            set.insert("buffering".to_owned(), "off".to_owned());
        }
        let e = estimate(&both, Strategy::default()).unwrap();
        assert!(matches!(e.lock, Lock::AccessExclusive));
        // An exclusion constraint's index takes the same per-parameter lock, and
        // the estimate names the constraint, not an index of the user's (DEC-2448.4).
        let mut tuned = change(pbps_model::IndexMethod::Gist);
        if let Change::Index(IndexChange::SetIndexStorageParameters { target, .. }) = &mut tuned {
            *target = pbps_model::IndexPart::Exclusion("x".into());
        }
        let e = estimate(&tuned, Strategy::default()).unwrap();
        assert!(matches!(e.lock, Lock::ShareUpdateExclusive));
        assert!(e.about.contains("exclusion constraint x"), "{e:?}");
        if let Change::Index(IndexChange::SetIndexStorageParameters { set, .. }) = &mut tuned {
            set.insert("buffering".to_owned(), "off".to_owned());
        }
        let e = estimate(&tuned, Strategy::default()).unwrap();
        assert!(matches!(e.lock, Lock::AccessExclusive));
    }

    /// A storage parameter change rebuilds and reads nothing, and takes the
    /// strongest lock among its parameters: `user_catalog_table` takes
    /// `AccessExclusiveLock`, the rest `ShareUpdateExclusiveLock` (#1477
    /// review).
    #[test]
    fn a_storage_parameter_change_takes_its_strongest_parameters_lock() {
        let change = |set: &[&str], reset: &[&str]| {
            Change::TableProperty(TablePropertyChange::SetStorageParameters {
                uid: "t_000000".parse().unwrap(),
                table: tname("app.t"),
                set: set
                    .iter()
                    .map(|k| ((*k).to_owned(), "true".to_owned()))
                    .collect(),
                reset: reset.iter().map(|k| (*k).to_owned()).collect(),
            })
        };
        let lock = |c: &Change| {
            let e = estimate(c, Strategy::default()).expect("an estimate");
            assert!(matches!(e.rewrite, Rewrite::No) && matches!(e.reads, Reads::Nothing));
            e.lock
        };
        assert!(matches!(
            lock(&change(&["autovacuum_enabled"], &["fillfactor"])),
            Lock::ShareUpdateExclusive
        ));
        assert!(matches!(
            lock(&change(&["user_catalog_table"], &[])),
            Lock::AccessExclusive
        ));
        assert!(matches!(
            lock(&change(&["autovacuum_enabled"], &["user_catalog_table"])),
            Lock::AccessExclusive
        ));
    }

    /// Every replica identity, and the return to the default, rebuilds and
    /// reads nothing but takes `AccessExclusiveLock` (measured on 16 and 18,
    /// #1478).
    #[test]
    fn every_replica_identity_change_takes_an_access_exclusive_lock() {
        use pbps_model::ReplicaIdentity;
        for to in [
            None,
            Some(ReplicaIdentity::Full),
            Some(ReplicaIdentity::Nothing),
            Some(ReplicaIdentity::PrimaryKey),
            Some(ReplicaIdentity::Unique("uq".into())),
            Some(ReplicaIdentity::Index("ix".into())),
        ] {
            let change = Change::TableProperty(TablePropertyChange::SetReplicaIdentity {
                uid: "t_000000".parse().unwrap(),
                table: tname("app.t"),
                to: to.clone(),
            });
            let e = estimate(&change, Strategy::default())
                .unwrap_or_else(|| panic!("no estimate for {to:?}"));
            assert!(matches!(e.rewrite, Rewrite::No), "{to:?}");
            assert!(matches!(e.reads, Reads::Nothing), "{to:?}");
            assert!(matches!(e.lock, Lock::AccessExclusive), "{to:?}");
        }
    }

    #[test]
    fn planned_estimates_keep_change_indices_and_each_statements_strategy() {
        use pbps_model::PlannedChange;
        let index = |online| {
            let mut p = PlannedChange::new(Change::Index(IndexChange::AddIndex {
                table: tname("app.t"),
                name: "ix".into(),
                index: Box::new(pbps_model::Index {
                    columns: vec![pbps_model::IndexColumn {
                        key: pbps_model::IndexKey::Column("v".into()),
                        descending: false,
                        opclass: None,
                        collation: None,
                        opclass_parameters: Default::default(),
                    }],
                    include: Vec::new(),
                    unique: false,
                    filter: None,
                    method: Default::default(),
                    storage_parameters: Default::default(),
                    filegroup: None,
                }),
                clustered: false,
                rehearsal: None,
            }));
            p.strategy = Strategy {
                online,
                ..Strategy::default()
            };
            p
        };
        let cs = ChangeSet {
            changes: vec![
                index(false),
                PlannedChange::new(Change::Index(IndexChange::DropIndex {
                    table: tname("app.t"),
                    name: "old".into(),
                })),
                index(true),
            ],
        };
        let got = planned_estimates(&cs);
        assert_eq!(
            got.iter().map(|(i, e)| (*i, e.lock)).collect::<Vec<_>>(),
            [(0, Lock::Share), (2, Lock::ShareUpdateExclusive)]
        );
        assert_eq!(
            estimates(&cs, Strategy::default())
                .iter()
                .map(|e| e.lock)
                .collect::<Vec<_>>(),
            [Lock::Share, Lock::Share],
            "the legacy global-strategy API keeps its contract"
        );
    }

    /// DECISIONS 409: a table this plan renames is described by its new name
    /// and measured under the one the catalog still has.
    ///
    /// The two names have to be right independently — the operator reads the
    /// first and [`against`] queries the second — so both are asserted for
    /// every arm that carries a table a rename can move.
    #[test]
    fn a_table_this_plan_renames_is_measured_under_the_name_the_catalog_has() {
        use pbps_model::{ChangeSet, PlannedChange};

        let cs = ChangeSet {
            changes: vec![
                PlannedChange::new(Change::Table(TableChange::RenameTable {
                    uid: "t_aaaaaa".parse().expect("a uid"),
                    from: tname("app.client"),
                    to: tname("app.customer"),
                    defaults: Vec::new(),
                })),
                PlannedChange::new(Change::Column(ColumnChange::AlterColumnType {
                    uid: "c_aaaaaa".parse().expect("a uid"),
                    column: cref("app.customer.v"),
                    from: ty("integer"),
                    to: ty("bigint"),
                    from_nullable: true,
                    to_nullable: true,
                    through_external_partitions: false,
                    from_collation: None,
                    to_collation: None,
                    using: None,
                })),
                PlannedChange::new(Change::Column(ColumnChange::RenameColumn {
                    uid: "c_aaaaaa".parse().expect("a uid"),
                    table: tname("app.customer"),
                    from: "v".into(),
                    to: "amount".into(),
                    table_was: None,
                })),
                // A table this plan leaves alone, to show the translation is a
                // lookup and not a rewrite of every name in sight.
                PlannedChange::new(Change::Column(ColumnChange::AlterColumnType {
                    uid: "c_cccccc".parse().expect("a uid"),
                    column: cref("app.invoice.v"),
                    from: ty("integer"),
                    to: ty("bigint"),
                    from_nullable: true,
                    to_nullable: true,
                    through_external_partitions: false,
                    from_collation: None,
                    to_collation: None,
                    using: None,
                })),
            ],
        };
        let got: Vec<(String, String)> = estimates(&cs, Strategy::default())
            .iter()
            .map(|e| {
                let CatalogSource::Stored { table, .. } = &e.source else {
                    panic!("no table in this plan is new");
                };
                (e.table.raw().to_string(), table.raw().to_string())
            })
            .collect();
        assert_eq!(
            got,
            [
                // The rename's own estimate is about the table it finds, so it
                // names the old one on both sides already.
                ("app.client".to_owned(), "app.client".to_owned()),
                ("app.customer".to_owned(), "app.client".to_owned()),
                ("app.customer".to_owned(), "app.client".to_owned()),
                ("app.invoice".to_owned(), "app.invoice".to_owned()),
            ],
            "the plan's name to read, the catalog's name to measure"
        );
    }

    /// A replica identity set before the renames runs under a name the final
    /// plan may give to another table; it is measured by its own UID (#1620
    /// review).
    #[test]
    fn an_early_replica_identity_is_measured_as_its_own_table() {
        use pbps_model::{ChangeSet, PlannedChange, ReplicaIdentity};
        let identity = |uid: &str, table| {
            PlannedChange::new(Change::TableProperty(
                TablePropertyChange::SetReplicaIdentity {
                    uid: uid.parse().unwrap(),
                    table: tname(table),
                    to: Some(ReplicaIdentity::Full),
                },
            ))
        };
        let rename = |uid: &str, from, to| {
            PlannedChange::new(Change::Table(TableChange::RenameTable {
                uid: uid.parse().unwrap(),
                from: tname(from),
                to: tname(to),
                defaults: Vec::new(),
            }))
        };
        let stored = |table| CatalogSource::Stored {
            table: tname(table),
            column: None,
        };
        // The chain a -> b, b -> c: `app.b`'s early identity runs under
        // `app.b`, which ends the plan naming the table that was `app.a`.
        let cs = ChangeSet {
            changes: vec![
                identity("t_bbbbbb", "app.b"),
                rename("t_bbbbbb", "app.b", "app.c"),
                rename("t_aaaaaa", "app.a", "app.b"),
                // The same change after the renames, under its final name.
                identity("t_aaaaaa", "app.b"),
                // A table no rename touches keeps its own name.
                identity("t_dddddd", "app.d"),
            ],
        };
        let es = planned_estimates(&cs);
        assert_eq!(es[0].0, 0);
        assert_eq!(es[0].1.source, stored("app.b"), "not app.a's rows");
        assert_eq!(es[3].0, 3);
        assert_eq!(es[3].1.source, stored("app.a"));
        assert_eq!(es[4].1.source, stored("app.d"));

        // A new table reusing the vacated name is not the one measured.
        let cs = ChangeSet {
            changes: vec![
                identity("t_bbbbbb", "app.b"),
                rename("t_bbbbbb", "app.b", "app.c"),
                PlannedChange::new(Change::Table(TableChange::CreateTable {
                    uid: "t_eeeeee".parse().unwrap(),
                    name: tname("app.b"),
                    table: Box::default(),
                    beside_default: None,
                    moves_at_most: None,
                })),
            ],
        };
        let es = planned_estimates(&cs);
        assert_eq!(es[0].1.source, stored("app.b"), "not the created table");
    }

    #[test]
    fn renamed_columns_keep_the_catalog_spelling_and_the_plan_label() {
        use pbps_model::PlannedChange;
        let alter = |uid: &str, column| {
            PlannedChange::new(Change::Column(ColumnChange::AlterColumnType {
                uid: uid.parse().unwrap(),
                column: cref(column),
                from: ty("integer"),
                to: ty("bigint"),
                from_nullable: true,
                to_nullable: true,
                through_external_partitions: false,
                from_collation: None,
                to_collation: None,
                using: None,
            }))
        };
        let mut cs = ChangeSet {
            changes: vec![
                alter("c_aaaaaa", "app.customer.amount"),
                alter("c_bbbbbb", "app.other.amount"),
                PlannedChange::new(Change::Column(ColumnChange::AlterColumnNullability {
                    uid: "c_cccccc".parse().unwrap(),
                    column: cref("app.customer.required"),
                    ty: ty("integer"),
                    to_nullable: false,
                    through_external_partitions: false,
                    collation: None,
                })),
                PlannedChange::new(Change::Column(ColumnChange::RenameColumn {
                    uid: "c_aaaaaa".parse().unwrap(),
                    table: tname("app.customer"),
                    from: "v".into(),
                    to: "amount".into(),
                    table_was: None,
                })),
                PlannedChange::new(Change::Column(ColumnChange::RenameColumn {
                    uid: "c_cccccc".parse().unwrap(),
                    table: tname("app.customer"),
                    from: "n".into(),
                    to: "required".into(),
                    table_was: None,
                })),
                PlannedChange::new(Change::Table(TableChange::RenameTable {
                    uid: "t_aaaaaa".parse().unwrap(),
                    from: tname("app.client"),
                    to: tname("app.customer"),
                    defaults: Vec::new(),
                })),
            ],
        };
        // Statement spellings describe the point after their renames.
        cs.changes.rotate_right(3);
        cs.changes[..3].rotate_right(1);
        let es = estimates(&cs, Strategy::default());
        for (index, table, column) in [
            (3, "app.client", "v"),
            (4, "app.other", "amount"),
            (5, "app.client", "n"),
        ] {
            assert_eq!(
                es[index].source,
                CatalogSource::Stored {
                    table: tname(table),
                    column: Some(column.into())
                }
            );
        }
        assert_eq!(es[3].table, tname("app.customer"));
        assert!(es[3].about.contains("amount"));
        assert!(es[5].about.contains("required"));
    }

    #[test]
    fn reused_table_names_do_not_merge_created_and_stored_identities() {
        use pbps_model::PlannedChange;
        let index = |table| {
            PlannedChange::new(Change::Index(IndexChange::AddIndex {
                table: tname(table),
                name: "ix".into(),
                index: Box::new(pbps_model::Index {
                    columns: vec![pbps_model::IndexColumn {
                        key: pbps_model::IndexKey::Column("v".into()),
                        descending: false,
                        opclass: None,
                        collation: None,
                        opclass_parameters: Default::default(),
                    }],
                    include: vec![],
                    unique: false,
                    filter: None,
                    method: Default::default(),
                    storage_parameters: Default::default(),
                    filegroup: None,
                }),
                clustered: false,
                rehearsal: None,
            }))
        };
        let cs = ChangeSet {
            changes: vec![
                PlannedChange::new(Change::Table(TableChange::RenameTable {
                    uid: "t_aaaaaa".parse().unwrap(),
                    from: tname("app.t"),
                    to: tname("app.kept"),
                    defaults: Vec::new(),
                })),
                PlannedChange::new(Change::Table(TableChange::CreateTable {
                    uid: "t_bbbbbb".parse().unwrap(),
                    name: tname("app.t"),
                    table: Box::default(),
                    beside_default: None,
                    moves_at_most: None,
                })),
                index("app.t"),
                index("app.kept"),
                index("app.other"),
            ],
        };
        let es = planned_estimates(&cs);
        assert_eq!(es.iter().map(|(i, _)| *i).collect::<Vec<_>>(), [0, 2, 3, 4]);
        let original = CatalogSource::Stored {
            table: tname("app.t"),
            column: None,
        };
        assert_eq!(
            es[0].1.source, original,
            "the rename still describes the old UID"
        );
        assert_eq!(es[1].1.source, CatalogSource::Created);
        assert_eq!(
            es[2].1.source, original,
            "the renamed table still owns its old statistics"
        );
        assert_eq!(
            es[3].1.source,
            CatalogSource::Stored {
                table: tname("app.other"),
                column: None
            }
        );
        // Even a new table subsequently renamed has no stored identity.
        let mut renamed = cs;
        renamed.changes.push(PlannedChange::new(Change::Table(
            TableChange::RenameTable {
                uid: "t_bbbbbb".parse().unwrap(),
                from: tname("app.t"),
                to: tname("app.fresh"),
                defaults: Vec::new(),
            },
        )));
        renamed.changes.push(index("app.fresh"));
        let es = planned_estimates(&renamed);
        assert_eq!(es[es.len() - 2].1.source, CatalogSource::Created);
        assert_eq!(es.last().unwrap().1.source, CatalogSource::Created);
    }

    /// The rule the measured matrix draws: a rewrite is avoided only where the
    /// target imposes no new constraint on the bytes already stored.
    ///
    /// The pairs that look free and are not are the point of the test. The
    /// engine's own verdict on every one of them is re-measured by the live
    /// suite, which is what would catch this table going stale.
    #[test]
    fn only_a_target_that_constrains_no_byte_avoids_the_rebuild() {
        for (from, to) in [
            ("character varying(5)", "character varying(10)"),
            ("character varying(5)", "character varying"),
            ("character varying(5)", "text"),
            ("character varying", "text"),
            ("text", "character varying"),
            ("numeric(10,2)", "numeric"),
            ("numeric(10,2)", "numeric(12,2)"),
            ("integer", "integer"),
            // Binary-coercible casts of the types DEC-1634.1 added.
            ("cidr", "inet"),
            ("xml", "text"),
            ("xml", "character varying"),
        ] {
            assert_eq!(
                rewrites(&ty(from), &ty(to)),
                Rewrite::No,
                "{from} -> {to} rewrites nothing"
            );
        }
        for (from, to) in [
            // The textbook widening, and the reason this module exists.
            ("integer", "bigint"),
            ("bigint", "integer"),
            ("real", "double precision"),
            // Widening the precision is free and widening the scale is not.
            ("numeric(10,2)", "numeric(10,4)"),
            ("numeric", "numeric(10,2)"),
            // `character` is blank-padded, so its width is in every row.
            ("character(5)", "character(10)"),
            ("character(5)", "text"),
            ("character varying(10)", "character varying(5)"),
            ("character varying(10)", "character(10)"),
            ("text", "character varying(20)"),
            ("jsonb", "json"),
            ("json", "jsonb"),
            ("date", "timestamp"),
            // A function cast, not a relabelling: it clears host bits.
            ("inet", "cidr"),
            // The bound is a check on every row, and a string is rendered.
            ("xml", "character varying(10)"),
            ("xml", "character(10)"),
            ("inet", "text"),
            ("tsvector", "text"),
            ("macaddr", "character varying"),
        ] {
            assert_eq!(
                rewrites(&ty(from), &ty(to)),
                Rewrite::Yes,
                "{from} -> {to} rebuilds the table"
            );
        }
    }

    /// DEC-3286.1: an exclusion's index is rebuilt by a retype that rewrites
    /// the table or changes the operator class, and by nothing that keeps both
    /// (measured on 16.15 and 18.6, the index's `relfilenode`).
    #[test]
    fn a_retype_rebuilds_an_index_unless_it_keeps_the_bytes_and_the_operator_class() {
        let alter = |from: &str, to: &str, to_collation: Option<&str>, using: Option<String>| {
            Change::Column(ColumnChange::AlterColumnType {
                uid: "c_aaaaaa".parse().unwrap(),
                column: cref("app.t.v"),
                from: ty(from),
                to: ty(to),
                from_nullable: true,
                to_nullable: true,
                through_external_partitions: false,
                from_collation: None,
                to_collation: to_collation.map(pbps_model::Collation::new),
                using,
            })
        };
        let plain = |from, to| change_rebuilds_index(&alter(from, to, None, None));
        // Kept: the bytes and the class hold.
        for (from, to) in [
            ("varchar(10)", "varchar(40)"),
            ("varchar(10)", "varchar"),
            ("varchar(10)", "text"),
            ("text", "varchar"),
            ("numeric(10,2)", "numeric"),
            ("numeric(10,2)", "numeric(12,2)"),
            ("timestamp(3)", "timestamp(6)"),
        ] {
            assert!(!plain(from, to), "{from} -> {to}");
        }
        // Negatives: a rewrite, and a class change that rewrites nothing.
        for (from, to) in [
            ("varchar(40)", "varchar(10)"),
            ("text", "varchar(40)"),
            ("integer", "bigint"),
            ("numeric(10,2)", "numeric(10,4)"),
            ("cidr", "inet"),
        ] {
            assert!(plain(from, to), "{from} -> {to}");
        }
        // Negatives: a collation, a `USING` expression, and what is not a retype.
        assert!(change_rebuilds_index(&alter(
            "varchar(10)",
            "varchar(40)",
            Some("C"),
            None
        )));
        assert!(change_rebuilds_index(&alter(
            "varchar(10)",
            "varchar(40)",
            None,
            Some("v::varchar(40)".into())
        )));
        assert!(change_rebuilds_index(&Change::Column(
            ColumnChange::DropColumn {
                uid: "c_aaaaaa".parse().unwrap(),
                column: cref("app.t.v"),
            }
        )));
    }

    /// #415: a temporal type rewrites only when its fractional-second
    /// precision narrows, and an omitted precision is the engine's 6 — the
    /// rule the live matrix measured over all four types. The other temporal
    /// changes keep the answers they had: into another base is a rebuild,
    /// and `timestamp -> timestamptz` stays the session's question.
    #[test]
    fn a_temporal_precision_rewrites_only_when_it_narrows() {
        for (from, to) in [
            ("timestamp(3)", "timestamp(6)"),
            ("timestamp(0)", "timestamp"),
            ("timestamp", "timestamp(6)"),
            ("timestamp(6)", "timestamp"),
            ("timestamptz(2)", "timestamptz(5)"),
            ("time(1)", "time"),
            ("timetz(4)", "timetz(4)"),
        ] {
            assert_eq!(
                rewrites(&ty(from), &ty(to)),
                Rewrite::No,
                "{from} -> {to} rewrites nothing"
            );
        }
        for (from, to) in [
            ("timestamp(6)", "timestamp(3)"),
            ("timestamp", "timestamp(5)"),
            ("timestamptz", "timestamptz(0)"),
            ("time(2)", "time(1)"),
            ("timetz", "timetz(3)"),
            // A different base is not a precision change at all.
            ("time(3)", "timestamp(3)"),
        ] {
            assert_eq!(
                rewrites(&ty(from), &ty(to)),
                Rewrite::Yes,
                "{from} -> {to} rebuilds the table"
            );
        }
        assert!(matches!(
            rewrites(&ty("timestamp(3)"), &ty("timestamptz(6)")),
            Rewrite::Unknown(_)
        ));
    }

    /// A change whose cost the applying session decides is never answered from
    /// the declaration, and the reason travels with the answer.
    #[test]
    fn a_cost_the_session_decides_is_unknown_and_says_which_setting() {
        let Rewrite::Unknown(why) = rewrites(&ty("timestamp"), &ty("timestamptz")) else {
            panic!("the session's TimeZone decides this one");
        };
        assert!(why.contains("TimeZone"), "{why}");
    }

    /// The limit ADR-0012 states in as many words: `relfilenode` answers "was
    /// the table rebuilt" and says nothing about a full scan. Two changes that
    /// rewrite nothing, and one of them reads every row.
    #[test]
    fn rewriting_nothing_is_not_the_same_as_reading_nothing() {
        let tightened = estimate(
            &Change::Column(ColumnChange::AlterColumnNullability {
                uid: "c_aaaaaa".parse().expect("a uid"),
                column: cref("app.t.v"),
                ty: ty("integer"),
                to_nullable: false,
                through_external_partitions: false,
                collation: None,
            }),
            Strategy::default(),
        )
        .expect("an estimate");
        assert_eq!(tightened.rewrite, Rewrite::No);
        assert_eq!(tightened.reads, Reads::EveryRow);
        assert!(
            !tightened.is_cheap(),
            "a full scan under an exclusive lock is not cheap"
        );

        let widened = estimate(
            &Change::Column(ColumnChange::AlterColumnType {
                uid: "c_aaaaaa".parse().expect("a uid"),
                column: cref("app.t.v"),
                from: ty("varchar(10)"),
                to: ty("varchar(20)"),
                from_nullable: true,
                to_nullable: true,
                through_external_partitions: false,
                from_collation: None,
                to_collation: None,
                using: None,
            }),
            Strategy::default(),
        )
        .expect("an estimate");
        assert_eq!(widened.rewrite, Rewrite::No);
        assert_eq!(widened.reads, Reads::Nothing);
        assert!(widened.is_cheap());
    }

    #[test]
    fn nullability_folded_into_a_type_change_keeps_its_scan_requirement() {
        for (from_nullable, to_nullable) in
            [(true, false), (true, true), (false, false), (false, true)]
        {
            let e = estimate(
                &Change::Column(ColumnChange::AlterColumnType {
                    uid: "c_aaaaaa".parse().unwrap(),
                    column: cref("app.t.v"),
                    from: ty("varchar(10)"),
                    to: ty("varchar(20)"),
                    from_nullable,
                    to_nullable,
                    through_external_partitions: false,
                    from_collation: None,
                    to_collation: None,
                    using: None,
                }),
                Strategy::default(),
            )
            .unwrap();
            assert_eq!(e.rewrite, Rewrite::No);
            assert_eq!(e.lock, Lock::AccessExclusive);
            assert_eq!(
                e.reads,
                if from_nullable && !to_nullable {
                    Reads::EveryRow
                } else {
                    Reads::Nothing
                }
            );
            assert_eq!(e.is_cheap(), !from_nullable || to_nullable);
        }
    }

    #[test]
    fn nullability_check_removals_follow_only_the_executed_prefix_and_identity() {
        use pbps_model::PlannedChange;
        let tighten = |uid: &str, table| {
            PlannedChange::new(Change::Column(ColumnChange::AlterColumnNullability {
                uid: uid.parse().unwrap(),
                column: tname(table).column("v"),
                ty: ty("integer"),
                to_nullable: false,
                through_external_partitions: false,
                collation: None,
            }))
        };
        let drop = |table, name: &str| {
            PlannedChange::new(Change::Constraint(ConstraintChange::DropCheck {
                table: tname(table),
                name: name.into(),
            }))
        };
        let cs = ChangeSet {
            changes: vec![
                tighten("c_aaaaaa", "app.t"),
                drop("app.t", "gone\"check"),
                drop("app.other", "unrelated"),
                PlannedChange::new(Change::Table(TableChange::RenameTable {
                    uid: "t_aaaaaa".parse().unwrap(),
                    from: tname("app.t"),
                    to: tname("app.kept"),
                    defaults: Vec::new(),
                })),
                tighten("c_aaaaaa", "app.kept"),
                drop("app.kept", "later"),
                tighten("c_aaaaaa", "app.kept"),
                PlannedChange::new(Change::Table(TableChange::CreateTable {
                    uid: "t_bbbbbb".parse().unwrap(),
                    name: tname("app.t"),
                    table: Box::new(pbps_model::Table {
                        columns: [("v".into(), pbps_model::Column::new(ty("integer")))].into(),
                        ..Default::default()
                    }),
                    beside_default: None,
                    moves_at_most: None,
                })),
                tighten("c_bbbbbb", "app.t"),
            ],
        };
        let es = planned_estimates(&cs);
        let names = |index| {
            &es.iter()
                .find(|(i, _)| *i == index)
                .unwrap()
                .1
                .removed_checks
        };
        assert!(
            names(0).is_empty(),
            "a future drop cannot remove a current proof"
        );
        assert_eq!(names(4), &BTreeSet::from(["gone\"check".into()]));
        assert_eq!(
            names(6),
            &BTreeSet::from(["gone\"check".into(), "later".into()])
        );
        assert!(
            names(8).is_empty(),
            "a new identity cannot inherit old CHECK removals"
        );
    }

    /// ADR-0012 §4's ruled-out guess: an unparsed default expression is
    /// `unknown`, never free.
    #[test]
    fn an_unparsed_default_is_never_called_cheap() {
        let column = |default: &str| {
            let mut c = pbps_model::Column::new(ty("uuid"));
            c.value_source = pbps_model::ValueSource::Default(default.to_owned());
            Change::Column(ColumnChange::AddColumn {
                uid: "c_aaaaaa".parse().expect("a uid"),
                table: tname("app.t"),
                name: "v".into(),
                column: Box::new(c),
            })
        };
        let guessed =
            estimate(&column("gen_random_uuid()"), Strategy::default()).expect("an estimate");
        assert!(
            matches!(guessed.rewrite, Rewrite::Unknown(_)),
            "{guessed:#?}"
        );
        assert!(!guessed.is_cheap(), "{guessed:#?}");

        // A literal is a literal, and the engine writes no row for it.
        let literal = estimate(&column("'2026-01-02'"), Strategy::default()).expect("an estimate");
        assert_eq!(literal.rewrite, Rewrite::No);
        assert!(literal.is_cheap(), "{literal:#?}");
    }

    #[test]
    fn a_nullable_stored_generated_add_rewrites_and_reads_every_row() {
        let mut column = pbps_model::Column::new(ty("integer"));
        column.value_source = pbps_model::ValueSource::Generated(pbps_model::Generated {
            expression: "a * 2".into(),
            stored: true,
        });
        assert!(column.nullable);
        let change = Change::Column(ColumnChange::AddColumn {
            uid: "c_1402aa".parse().unwrap(),
            table: tname("app.t"),
            name: "g".into(),
            column: Box::new(column),
        });
        let cost = estimate(&change, Strategy::default()).unwrap();
        assert_eq!(cost.rewrite, Rewrite::Yes);
        assert_eq!(cost.reads, Reads::EveryRow);
        assert_eq!(cost.lock, Lock::AccessExclusive);
        assert!(!cost.is_cheap());
        for source in [
            pbps_model::ValueSource::None,
            pbps_model::ValueSource::Default("7".into()),
        ] {
            let mut control = change.clone();
            let Change::Column(ColumnChange::AddColumn { column, .. }) = &mut control else {
                unreachable!()
            };
            column.value_source = source;
            let cost = estimate(&control, Strategy::default()).unwrap();
            assert_eq!(cost.rewrite, Rewrite::No);
            assert_eq!(cost.reads, Reads::Nothing);
        }
    }

    #[test]
    fn adding_an_identity_backfills_rows_without_an_explicit_default() {
        for identity in [
            None,
            Some(pbps_model::Identity {
                seed: 1,
                increment: 1,
                options: Default::default(),
            }),
        ] {
            let mut column = pbps_model::Column::new(ty("integer"));
            column.value_source = identity.map_or(
                pbps_model::ValueSource::None,
                pbps_model::ValueSource::Identity,
            );
            column.nullable = identity.is_none();
            let change = Change::Column(ColumnChange::AddColumn {
                uid: "c_aaaaaa".parse().expect("a uid"),
                table: tname("app.t"),
                name: "v".into(),
                column: Box::new(column),
            });
            let ours = estimate(&change, Strategy::default()).expect("an estimate");
            let (rewrite, reads) = if identity.is_some() {
                (Rewrite::Yes, Reads::EveryRow)
            } else {
                (Rewrite::No, Reads::Nothing)
            };
            assert_eq!(ours.rewrite, rewrite);
            assert_eq!(ours.reads, reads);
            assert_eq!(ours.lock, Lock::AccessExclusive);
            assert_eq!(ours.is_cheap(), identity.is_none());
        }
    }

    /// A `serial`'s `nextval` default is volatile: the engine computes it for
    /// every stored row, rewriting the table as an identity does (#1631).
    #[test]
    fn adding_a_serial_rewrites_the_table() {
        let mut column = pbps_model::Column::new(ty("integer")).not_null();
        column.value_source =
            pbps_model::ValueSource::Sequence(pbps_model::OwnedSequence::serial());
        let change = Change::Column(ColumnChange::AddColumn {
            uid: "c_aaaaaa".parse().expect("a uid"),
            table: tname("app.t"),
            name: "v".into(),
            column: Box::new(column),
        });
        let ours = estimate(&change, Strategy::default()).expect("an estimate");
        assert_eq!(ours.rewrite, Rewrite::Yes);
        assert_eq!(ours.reads, Reads::EveryRow);
        assert!(!ours.is_cheap(), "{ours:#?}");
    }

    /// A foreign key locks the table nobody was looking at.
    #[test]
    fn a_foreign_key_names_the_referenced_table_it_also_locks() {
        let change = Change::Constraint(ConstraintChange::AddForeignKey {
            table: tname("app.child"),
            name: "fk_child".into(),
            constraint: Box::new(pbps_model::ForeignKey {
                columns: vec!["parent_id".into()],
                references_table: tname("app.parent"),
                references_columns: vec!["id".into()],
                on_delete: pbps_model::ReferentialAction::NoAction,
                on_update: pbps_model::ReferentialAction::NoAction,
            }),
        });
        let e = estimate(&change, Strategy::default()).expect("an estimate");
        assert_eq!(e.lock, Lock::ShareRowExclusive);
        assert_eq!(e.also_locks, [tname("app.parent")]);
        assert_eq!(e.lock.blocks(), "writes");
        // A self-reference locks one table, and naming it twice would read as
        // two.
        let mut self_referencing = change.clone();
        if let Change::Constraint(ConstraintChange::AddForeignKey { constraint, .. }) =
            &mut self_referencing
        {
            constraint.references_table = tname("app.child");
        }
        assert!(
            estimate(&self_referencing, Strategy::default())
                .expect("an estimate")
                .also_locks
                .is_empty()
        );
    }

    /// `online` is a request, and whether the build honours it is the
    /// emitter's answer rather than this module's.
    ///
    /// Working it out again from the filter alone named the lighter lock for
    /// every ordinary index build — a plan taking `ShareLock`, which blocks
    /// writers, reported as taking one that blocks nothing.
    #[test]
    fn the_index_lock_is_the_one_the_emitter_will_actually_take() {
        let index = |filter: Option<&str>| {
            Change::Index(IndexChange::AddIndex {
                table: tname("app.t"),
                name: "ix".into(),
                index: Box::new(pbps_model::Index {
                    columns: vec![pbps_model::IndexColumn {
                        key: pbps_model::IndexKey::Column("v".into()),
                        descending: false,
                        opclass: None,
                        collation: None,
                        opclass_parameters: Default::default(),
                    }],
                    include: Vec::new(),
                    unique: false,
                    filter: filter.map(str::to_owned),
                    method: Default::default(),
                    storage_parameters: Default::default(),
                    filegroup: None,
                }),
                clustered: false,
                rehearsal: None,
            })
        };
        let online = Strategy {
            online: true,
            ..Default::default()
        };
        let lock = |change: &Change, strategy: Strategy| {
            estimate(change, strategy).expect("an estimate").lock
        };
        // No `online` asked for: an ordinary build, whatever the filter says.
        assert_eq!(lock(&index(None), Strategy::default()), Lock::Share);
        assert_eq!(
            lock(&index(Some("v > 0")), Strategy::default()),
            Lock::Share
        );
        // Asked for and honoured.
        assert_eq!(lock(&index(None), online), Lock::ShareUpdateExclusive);
        // Asked for and *dropped*, because a concurrent build cannot share a
        // batch with the path a filter binds under (DECISIONS 262). The
        // estimate has to follow the emitter, not the request.
        assert_eq!(lock(&index(Some("v > 0")), online), Lock::Share);
        for strategy in [Strategy::default(), online] {
            let partial = estimate(&index(Some("v > 0")), strategy).unwrap();
            for text in [
                "write-blocking lock while it builds",
                "filter requires a pinned search_path",
                "cannot share a batch with CONCURRENTLY",
                "decision 262",
            ] {
                assert!(partial.about.contains(text), "{}", partial.about);
            }
            assert_eq!(partial.reads, Reads::EveryRow);
            let ordinary = estimate(&index(None), strategy).unwrap();
            assert!(!ordinary.about.contains("partial index"));
            assert!(!ordinary.about.contains("decision 262"));
        }
        assert_eq!(Lock::Share.blocks(), "writes");
        assert_eq!(
            Lock::ShareUpdateExclusive.blocks(),
            "neither reads nor writes, only other schema changes"
        );
    }

    /// Nothing here may be read as a risk. The estimate has no risk class in
    /// it, and this is the test that says so out loud: the type that would
    /// carry one does not exist in this module.
    #[test]
    fn an_estimate_carries_no_risk_class() {
        // The prose above names `TypeChangeRisk` on purpose, to say what this
        // module is *not*. What must not appear is a line of code that reads or
        // produces one, so the comments are taken out before looking.
        let source = include_str!("estimate.rs");
        // Up to the tests, which name the forbidden words in order to forbid
        // them, and would otherwise be the only match.
        let source = &source[..source.find("#[cfg(test)]").expect("a test module")];
        let code: String = source
            .lines()
            .filter(|line| !line.trim_start().starts_with("//"))
            .collect::<Vec<_>>()
            .join("\n");
        for forbidden in ["RiskClass", "TypeChangeRisk", "risk_class"] {
            assert!(
                !code.contains(forbidden),
                "cost must never reach the gate or reclassify a change (ADR-0012 §3): {forbidden}"
            );
        }
    }

    /// A row count nobody has taken is not a row count of nothing.
    #[test]
    fn never_analyzed_is_its_own_answer() {
        assert_ne!(Rows::NeverAnalyzed, Rows::Estimated(0));
    }
    #[test]
    fn a_columns_first_managed_spelling_survives_a_scope_entry_then_rename() {
        use pbps_model::{Column, IdsFile, PlannedChange, Table, plan_names::PlanNames};
        let table = tname("app.child");
        let mut shape = Table::default();
        shape.columns.insert("v".into(), Column::new(ty("integer")));
        let changes = [
            Change::Partition(PartitionChange::DetachPartition {
                uid: "t_aaaaaa".parse().unwrap(),
                table: table.clone(),
                parent: tname("app.parent"),
                names: vec![],
                shape: Box::new(shape),
            }),
            Change::Column(ColumnChange::RenameColumn {
                uid: "c_aaaaaa".parse().unwrap(),
                table: table.clone(),
                from: "v".into(),
                to: "amount".into(),
                table_was: None,
            }),
            Change::Column(ColumnChange::AlterColumnNullability {
                uid: "c_aaaaaa".parse().unwrap(),
                column: table.column("amount"),
                ty: ty("integer"),
                to_nullable: false,
                through_external_partitions: false,
                collation: None,
            }),
        ]
        .map(PlannedChange::new);
        let ids = IdsFile {
            tables: [("t_aaaaaa".parse().unwrap(), table.clone())].into(),
            columns: [("c_aaaaaa".parse().unwrap(), table.column("amount"))].into(),
            ..Default::default()
        };
        let names = PlanNames::of(&changes, &ids).unwrap();
        assert!(
            names
                .column_at(
                    &"c_aaaaaa".parse().unwrap(),
                    pbps_model::plan_names::At::Start
                )
                .is_none()
        );
        let estimates = super::planned_estimates(&names);
        let (_, estimate) = estimates.iter().find(|(i, _)| *i == 2).unwrap();
        assert_eq!(
            estimate.source,
            CatalogSource::Stored {
                table,
                column: Some("v".into())
            }
        );
    }

    /// Adding an exclusion constraint is announced for what it costs: the engine
    /// takes the table exclusively, so reads wait too, and checks every row
    /// (measured on 16.15 and 18.6); dropping one is metadata (DEC-2448.3).
    #[test]
    fn an_exclusion_constraints_add_is_estimated_exclusive_and_its_drop_is_not() {
        let constraint = pbps_model::ExclusionConstraint {
            method: pbps_model::IndexMethod::Btree,
            keys: vec![pbps_model::ExclusionKey {
                key: pbps_model::IndexColumn::column("a"),
                operator: pbps_model::OperatorRef::symbol("=").unwrap(),
            }],
            include: Vec::new(),
            filter: None,
            storage_parameters: Default::default(),
            timing: pbps_model::ExclusionTiming::Immediate,
        };
        let add = Change::Constraint(ConstraintChange::SetExclusion {
            table: tname("app.t"),
            name: "x".into(),
            from: None,
            to: Some(Box::new(constraint.clone())),
            rehearsal: None,
        });
        let e = estimate(&add, Strategy::default()).expect("an estimate");
        assert!(matches!(e.lock, Lock::AccessExclusive));
        assert!(matches!(e.reads, Reads::EveryRow), "{e:?}");
        assert!(e.about.contains("exclusion constraint x"), "{e:?}");
        let drop = Change::Constraint(ConstraintChange::SetExclusion {
            table: tname("app.t"),
            name: "x".into(),
            from: Some(Box::new(constraint)),
            to: None,
            rehearsal: None,
        });
        assert!(estimate(&drop, Strategy::default()).is_none());
    }
}
