//! Reading a live database back into the model — the heart of `pbps pull`.
//!
//! # Shape
//!
//! The catalog queries and the model assembly are deliberately separated: the
//! `Raw*` structs are plain data mirroring the catalog views, [`assemble`] is a
//! pure function from them to a [`Schema`], and only [`introspect`] touches a
//! connection. Everything that can be wrong here — a type read back differently
//! than declared, an index losing its INCLUDE columns — is in `assemble`, and a
//! pure `assemble` can be pinned by tests without a server in the room.
//!
//! # What cannot be expressed
//!
//! The model does not cover everything a database can hold (computed columns,
//! clustered-ness, a column's non-default collation). Those are **reported,
//! never silently dropped**: a `pull` that quietly loses a computed column
//! would produce declarations that plan the column's destruction on the next
//! run, and one that quietly loses a `COLLATE` would produce a declaration
//! that reads as complete while a bootstrap onto a fresh database silently
//! changes what every comparison and index seek on that column means. The
//! caller decides whether the warnings are acceptable.

use std::collections::{BTreeMap, BTreeSet};

use pbps_dialect::DialectError;
use pbps_model::{
    CheckConstraint, Clustered, Column, ColumnType, ForeignKey, Identity, Index, IndexColumn,
    Module, ObjectName, PrimaryKey, ReferentialAction, Schema, Table, TableName, TypeArg,
    UniqueConstraint,
};

use crate::types;
use pbps_db::pull::{group, record_limitation};

// The shapes a pull returns are `pbps-db`'s, filled here from `sys.*` and
// re-exported under the paths this crate's callers and tests have always used
// (DECISIONS 417).
pub use pbps_db::catalog::{Limitation, LimitationTarget, Pulled, Unexpressible, UnmanagedModule};

/// One row of `sys.tables`.
#[derive(Debug, Clone)]
pub struct RawTable {
    pub object_id: i32,
    pub schema: String,
    pub name: String,
    /// `sys.tables.temporal_type`: zero is ordinary, one history, two versioned.
    pub temporal_type: u8,
    /// Whether `sys.periods` still defines `PERIOD FOR SYSTEM_TIME` on the table.
    pub has_period: bool,
    /// `sys.tables.ledger_type` (SQL Server 2022 and later): zero is ordinary,
    /// one a ledger history table, two updatable, three append-only.
    pub ledger_type: u8,
    /// A ledger table the engine kept, renamed, after `DROP TABLE`.
    pub is_dropped_ledger_table: bool,
    /// The ledger view the engine maintains for a ledger table.
    pub ledger_view_id: Option<i32>,
    /// `sys.tables.history_table_id`: a system-versioned table's history
    /// (#1176). `None` on an ordinary table, and where it cannot be read.
    pub history_table_id: Option<i32>,
    /// `history_retention_period` and its unit: `-1` is INFINITE, and the
    /// unit is 3 to 6 for a day, week, month or year. `(-1, -1)` on a
    /// server older than retention, which keeps every history row.
    pub retention: Option<(i32, i32)>,
    /// The period's start and end columns, by name.
    pub period: Option<(String, String)>,
    /// The lowest and highest `data_compression` of the table's rows (its
    /// heap or clustered index), over its partitions.
    pub compression: Option<(u8, u8)>,
    /// Where the table's rows sit: its heap or its clustered index (#1227).
    pub base: RawBase,
}

/// What kind of data space an observation sits on (`sys.data_spaces.type`).
///
/// Four answers, because a declaration holds no data space and each answer
/// is a different thing to say: the database's default filegroup is the
/// engine's own placement and draws nothing; another filegroup is declared as
/// it is and noticed, because bootstrap places it on the target's default
/// (DEC-1227.1); a partition scheme is a layout bootstrap would silently
/// build as an unpartitioned one, so it is left out; and a row the login
/// cannot see is none of those and must not read as the first (#1227).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Placement {
    #[default]
    Filegroup,
    /// A filegroup that is not the database's default (`is_default = 0`).
    OffDefaultFilegroup,
    PartitionScheme,
    Unreadable,
}

impl Placement {
    /// By the catalog query's `space_type`: `PS`, a partition scheme; `FGN`, a
    /// filegroup other than the default; `NULL`, no data space row (or no
    /// `is_default`) visible; anything else (`FG`, `FX`), not a scheme.
    pub fn from_data_space(code: Option<&str>) -> Self {
        match code {
            Some("PS") => Self::PartitionScheme,
            Some("FGN") => Self::OffDefaultFilegroup,
            None => Self::Unreadable,
            Some(_) => Self::Filegroup,
        }
    }

    /// Whether a declaration can stand for the object: it sits on a
    /// filegroup, the default or not.
    pub fn on_a_filegroup(self) -> bool {
        matches!(self, Self::Filegroup | Self::OffDefaultFilegroup)
    }
}

/// The heap or clustered index that holds a table's rows.
#[derive(Debug, Clone)]
pub struct RawBase {
    /// The clustered index's name; `None` for a heap, and where unreadable.
    pub name: Option<pbps_model::ObjectLocalName>,
    /// `sys.indexes.type` of the row: zero a heap, one clustered, five a
    /// clustered columnstore. `None` where the table has no such row.
    pub index_type: Option<u8>,
    pub is_primary: bool,
    pub is_unique_constraint: bool,
    pub placement: Placement,
    /// The name of the filegroup the rows are on, where they are on one.
    pub filegroup: Option<String>,
}

impl RawBase {
    /// A table whose base the catalog did not answer for.
    pub fn unreadable() -> Self {
        Self {
            name: None,
            index_type: None,
            is_primary: false,
            is_unique_constraint: false,
            placement: Placement::Unreadable,
            filegroup: None,
        }
    }

    /// An ordinary heap, for fixtures that do not care where rows sit.
    pub fn heap() -> Self {
        Self {
            name: None,
            index_type: Some(0),
            is_primary: false,
            is_unique_constraint: false,
            placement: Placement::Filegroup,
            filegroup: None,
        }
    }

    /// The object holding the rows, as a limitation names it.
    fn owner(&self) -> String {
        let name = self.name.as_ref().map(|n| n.shown().to_string());
        match (self.index_type, name) {
            (Some(0), _) => "a heap".to_owned(),
            (Some(1), Some(n)) if self.is_primary => format!("clustered primary key `{n}`"),
            (Some(1), Some(n)) if self.is_unique_constraint => {
                format!("clustered unique constraint `{n}`")
            }
            (Some(1), Some(n)) => format!("clustered index `{n}`"),
            (Some(5), Some(n)) => format!("clustered columnstore index `{n}`"),
            (Some(code), Some(n)) => format!("index `{n}` ({})", index_type_name(code)),
            _ => "a heap or clustered index that cannot be read".to_owned(),
        }
    }
}

/// What each table with a period, or with a column the engine writes or
/// hides, reads as (#1176, DEC-1176.1): its `system_time`, or why it stays
/// out of the declarations. By the table's object id; a history table is
/// not a key, but part of its table's answer.
fn temporal_tables(raw: &RawCatalog) -> BTreeMap<i32, Result<pbps_model::SystemTime, String>> {
    let by_id: BTreeMap<i32, &RawTable> = raw.tables.iter().map(|t| (t.object_id, t)).collect();
    let columns = group(&raw.columns, |c| c.object_id);
    let mut out = BTreeMap::new();
    for t in &raw.tables {
        // The ledger is refused before this is asked, and a history is
        // answered by its table.
        if t.ledger_type != 0 || t.is_dropped_ledger_table || t.temporal_type == 1 {
            continue;
        }
        let cols = columns.get(&t.object_id).map_or(&[][..], Vec::as_slice);
        let engine_written = cols
            .iter()
            .any(|c| c.generated_always_type != 0 || c.is_hidden);
        if t.temporal_type == 0 && !t.has_period && !engine_written {
            continue;
        }
        out.insert(t.object_id, system_time(raw, t, cols, &by_id, &columns));
    }
    out
}

fn system_time(
    raw: &RawCatalog,
    t: &RawTable,
    cols: &[&RawColumn],
    by_id: &BTreeMap<i32, &RawTable>,
    columns: &BTreeMap<i32, Vec<&RawColumn>>,
) -> Result<pbps_model::SystemTime, String> {
    let Some((start, end)) = t.period.clone().filter(|_| t.has_period) else {
        return Err(if t.has_period || t.temporal_type == 2 {
            "its PERIOD FOR SYSTEM_TIME columns cannot be read".to_owned()
        } else {
            "a column the engine writes or hides (GENERATED ALWAYS or HIDDEN) outside a \
             PERIOD FOR SYSTEM_TIME, which pbps cannot express"
                .to_owned()
        });
    };
    for column in [&start, &end] {
        if !cols.iter().any(|c| &c.name == column) {
            return Err(format!("its period column `{column}` cannot be read"));
        }
    }
    // Every column the engine writes or hides is one of the period's, and
    // the period's are what the engine says they are.
    let mut hidden = 0;
    for c in cols {
        let expected = if c.name == start {
            1
        } else if c.name == end {
            2
        } else {
            0
        };
        if c.generated_always_type != expected {
            return Err(format!(
                "column `{}` is GENERATED ALWAYS (generated_always_type = {}), which pbps can \
                 express only as a period's start (1) or end (2)",
                c.name, c.generated_always_type
            ));
        }
        if c.is_hidden {
            if expected == 0 {
                return Err(format!(
                    "column `{}` is HIDDEN, which pbps can express only on a period's columns",
                    c.name
                ));
            }
            hidden += 1;
        }
    }
    let hidden = match hidden {
        0 => false,
        2 => true,
        _ => {
            return Err(
                "one of its period's columns is HIDDEN and the other is not, which pbps cannot \
                 express"
                    .to_owned(),
            );
        }
    };
    let versioning = match (t.temporal_type, t.history_table_id) {
        (0, _) => None,
        (2, Some(history)) => Some(versioning(
            raw,
            t,
            (&start, &end),
            cols,
            by_id.get(&history).copied(),
            columns.get(&history).map_or(&[][..], Vec::as_slice),
        )?),
        (2, None) => return Err("its history table cannot be read".to_owned()),
        (other, _) => return Err(format!("temporal_type = {other} is not one pbps knows")),
    };
    Ok(pbps_model::SystemTime {
        start: start.into(),
        end: end.into(),
        hidden,
        versioning,
    })
}

/// The history, held to the layout `CREATE TABLE … WITH (SYSTEM_VERSIONING
/// = ON (HISTORY_TABLE = …))` builds, which is the only one the model has
/// (DEC-1176.1, measured on 17.0): one clustered, non-unique index named
/// `ix_<history>` on `(end, start)`, nothing else, and the table's columns.
/// Compared by the same reads as an ordinary table's indexes, field by
/// field; never inferred from a name alone.
fn versioning(
    raw: &RawCatalog,
    t: &RawTable,
    (start, end): (&str, &str),
    cols: &[&RawColumn],
    history: Option<&RawTable>,
    history_cols: &[&RawColumn],
) -> Result<pbps_model::SystemVersioning, String> {
    let Some(h) = history.filter(|h| h.temporal_type == 1) else {
        return Err("its history table cannot be read".to_owned());
    };
    let name = TableName::new(h.schema.clone(), h.name.clone());
    let retention = match t.retention {
        Some((-1, _)) => None,
        Some((count, unit)) if count > 0 => {
            let unit = match unit {
                3 => pbps_model::RetentionUnit::Day,
                4 => pbps_model::RetentionUnit::Week,
                5 => pbps_model::RetentionUnit::Month,
                6 => pbps_model::RetentionUnit::Year,
                other => {
                    return Err(format!(
                        "its history retention unit ({other}) is not one pbps knows"
                    ));
                }
            };
            Some(pbps_model::Retention {
                count: count.unsigned_abs(),
                unit,
            })
        }
        Some((count, unit)) => {
            return Err(format!(
                "its history retention ({count}, unit {unit}) is not one pbps knows"
            ));
        }
        None => return Err("its history retention cannot be read".to_owned()),
    };
    let layout = |what: &str| {
        Err(format!(
            "its history table {name} {what}, and pbps holds only the layout SQL Server builds \
             for a new history table",
            name = name.shown()
        ))
    };
    let mirrors = history_cols.len() == cols.len()
        && history_cols.iter().zip(cols).all(|(h, c)| {
            h.name == c.name
                && h.type_name == c.type_name
                && h.max_length == c.max_length
                && h.precision == c.precision
                && h.scale == c.scale
                && h.is_nullable == c.is_nullable
                && h.collation == c.collation
        });
    if !mirrors {
        return layout("does not mirror the table's columns");
    }
    if history_cols.iter().any(|h| {
        h.default.is_some()
            || h.identity.is_some()
            || h.is_computed
            || h.generated_always_type != 0
            || h.is_hidden
    }) {
        return layout("has a default, identity or computed column of its own");
    }
    if raw.key_columns.iter().any(|k| k.object_id == h.object_id)
        || raw.checks.iter().any(|c| c.object_id == h.object_id)
        || raw
            .foreign_key_columns
            .iter()
            .any(|f| f.object_id == h.object_id)
    {
        return layout("has a constraint of its own");
    }
    let index: Vec<&RawIndexColumn> = raw
        .index_columns
        .iter()
        .filter(|i| i.object_id == h.object_id)
        .collect();
    let expected: pbps_model::ObjectLocalName = format!("ix_{}", h.name).into();
    if index.iter().any(|i| i.index_name != expected) {
        return layout(&format!(
            "has an index other than `{expected}`",
            expected = expected.shown(),
        ));
    }
    let keys: Vec<(&str, bool, bool)> = index
        .iter()
        .map(|i| (i.column.as_str(), i.is_descending, i.is_included))
        .collect();
    if keys != [(end, false, false), (start, false, false)] {
        return layout(&format!(
            "has no clustered index `{expected}` on ({end}, {start}) alone",
            expected = expected.shown(),
        ));
    }
    // Name the object that holds the history's rows, as the main table's
    // limitation does (DEC-1227.1), and keep a scheme apart from a placement
    // nobody could read: the first is established, the second is not.
    match h.base.placement {
        Placement::Filegroup | Placement::OffDefaultFilegroup => {}
        Placement::PartitionScheme => {
            return layout(&format!(
                "has its rows ({}) on a partition scheme",
                h.base.owner()
            ));
        }
        Placement::Unreadable => {
            return layout(&format!(
                "has rows ({}) whose storage placement cannot be read",
                h.base.owner()
            ));
        }
    }
    if index.iter().any(|i| {
        i.kind != IndexKind::Clustered
            || i.is_unique
            || i.filter.is_some()
            || i.is_disabled
            || i.ignore_dup_key
            || !i.placement.on_a_filegroup()
    }) {
        return layout(&format!(
            "has `{expected}` with options of its own",
            expected = expected.shown(),
        ));
    }
    // The engine compresses a new history PAGE where the edition does so by
    // itself and leaves it NONE elsewhere (Express, measured on 17.0), and an
    // ordinary table's compression is not read at all: either is the
    // default, and neither is held.
    match h.compression {
        Some((low, high)) if low == high && (low == 0 || low == 2) => {}
        _ => return layout("is compressed otherwise than PAGE or NONE throughout"),
    }
    Ok(pbps_model::SystemVersioning {
        history: name,
        retention,
    })
}

/// How a ledger table is named to the operator, by `sys.tables.ledger_type`.
fn ledger_type_name(code: u8) -> String {
    match code {
        1 => "a ledger history table".to_owned(),
        2 => "an updatable ledger table".to_owned(),
        3 => "an append-only ledger table".to_owned(),
        other => format!("a ledger table of `sys.tables.ledger_type` {other}"),
    }
}

/// One row of `sys.columns`, joined with its type, identity and default.
#[derive(Debug, Clone)]
pub struct RawColumn {
    pub object_id: i32,
    pub name: String,
    /// The type name as `sys.types` reports it.
    pub type_name: String,
    /// Bytes, not characters; `-1` for the `max` forms.
    pub max_length: i16,
    pub precision: u8,
    pub scale: u8,
    pub is_nullable: bool,
    pub is_computed: bool,
    /// Whether the type is a user-defined alias type.
    pub is_user_defined_type: bool,
    /// `(seed, increment)` when the column is IDENTITY.
    pub identity: Option<(i64, i64)>,
    /// The default definition as stored, wrapped in parentheses.
    pub default: Option<String>,
    /// The backing `sys.default_constraints` row, when a default exists.
    pub default_constraint: Option<(i32, pbps_model::ObjectLocalName)>,
    /// `sys.columns.collation_name`: `None` for a type with no collation at
    /// all (everything but the character types); `Some` names the collation a
    /// character column actually has, whether that is the database's default
    /// (inherited, or the same name spelled explicitly) or an explicit
    /// `COLLATE` that overrides it.
    pub collation: Option<String>,
    /// A computed column's expression as stored, wrapped in parentheses;
    /// `None` for an ordinary column and for one the reader may not see.
    pub computed_definition: Option<String>,
    /// `sys.computed_columns.is_persisted`; false for an ordinary column.
    pub computed_persisted: bool,
    /// `sys.columns.generated_always_type`: 1 and 2 are a period's start and
    /// end; zero is a column a row writes (#1176).
    pub generated_always_type: u8,
    /// `sys.columns.is_hidden`: left out of `SELECT *`.
    pub is_hidden: bool,
}

/// One column of a PRIMARY KEY or UNIQUE constraint, in key order.
#[derive(Debug, Clone)]
pub struct RawKeyColumn {
    pub is_disabled: bool,
    pub ignore_dup_key: bool,
    /// `sys.indexes.type` of the backing index: one clustered, two
    /// nonclustered rowstore, anything else a kind a key declaration cannot
    /// spell either.
    pub index_type: u8,
    /// The data space of the key's own backing index (#1227).
    pub placement: Placement,
    /// The name of the filegroup it is on, where it is on one (#2813).
    pub filegroup: Option<String>,
    pub object_id: i32,
    pub constraint_name: pbps_model::ObjectLocalName,
    pub is_primary: bool,
    pub column: String,
}

/// One column pair of a foreign key, in constraint-column order.
#[derive(Debug, Clone)]
pub struct RawForeignKeyColumn {
    pub object_id: i32,
    pub constraint_name: pbps_model::ObjectLocalName,
    pub ref_schema: String,
    pub ref_table: String,
    pub ref_object_id: i32,
    /// The name of the referenced key or unique index, as `key_index_id`
    /// resolves it.
    pub ref_key: Option<pbps_model::ObjectLocalName>,
    pub column: String,
    pub ref_column: String,
    /// `sys.foreign_keys.delete_referential_action`: 0..=3.
    pub on_delete: u8,
    pub on_update: u8,
    /// Enforcement and trust affect semantics but have no declaration syntax.
    pub is_disabled: bool,
    pub is_not_trusted: bool,
    pub is_not_for_replication: bool,
}

/// One row of `sys.check_constraints`.
#[derive(Debug, Clone)]
pub struct RawCheck {
    pub is_disabled: bool,
    pub is_not_trusted: bool,
    pub is_not_for_replication: bool,
    pub object_id: i32,
    pub constraint_object_id: i32,
    pub name: pbps_model::ObjectLocalName,
    pub definition: String,
}

/// One column of its own table that a check constraint's stored definition
/// names, as `sys.dm_sql_referenced_entities` resolved it (#1438).
///
/// The engine's answer, not a scan of the definition's spelling: it reads
/// `[m]` and `m` as the one column and knows which identifier is a column
/// (measured on 17.0, comment on #1438). A reader that cannot see a check's
/// definition sees none of its columns either.
#[derive(Debug, Clone)]
pub struct RawCheckColumn {
    pub constraint_object_id: i32,
    pub column: String,
}

/// What reads a column of its own table besides a key, an index's columns or
/// a check: a computed column's expression, or a filtered index's filter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColumnReader {
    Computed,
    Filter,
}

/// One column of its own table a computed column or a filtered index reads
/// (#2147, #2148), so the assembler can leave either out with a column it
/// leaves out instead of declaring an expression over a column the pulled
/// table does not have.
///
/// The engine's resolution, as for [`RawCheckColumn`], with the stored text
/// only to tell a computed column from a filtered index that share an id
/// (`catalog::READ_COLUMNS`).
#[derive(Debug, Clone)]
pub struct RawReadColumn {
    pub object_id: i32,
    pub reader: ColumnReader,
    /// The computed column's or the index's name.
    pub name: String,
    pub column: String,
}

/// The physical kind of an index, as `sys.indexes.type` reports it.
///
/// The declarations hold rowstore B-tree indexes, clustered or not (the
/// clustered one through the table's `clustered` selector, #1178). Every
/// other kind is a different physical object with the same catalog shape, so
/// the code travels rather than a `is_clustered` yes/no. Read as "clustered or
/// not", a columnstore, XML, spatial or hash index answered "not clustered"
/// and was adopted as a plain index it is not — bootstrapping a B-tree where
/// the database had a columnstore, or emitting a `CREATE INDEX` the engine
/// rejects.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IndexKind {
    /// `type = 1`: the clustered rowstore index, which is the table's rows.
    Clustered,
    /// `type = 2`: a nonclustered rowstore index.
    Nonclustered,
    /// Any other type, carried whole so the limitation can name what it was.
    /// A type this build does not know about lands here too: an unknown
    /// physical kind is not evidence of an ordinary one.
    Unmodelled(u8),
}

impl IndexKind {
    pub fn from_type_code(code: u8) -> Self {
        match code {
            1 => Self::Clustered,
            2 => Self::Nonclustered,
            other => Self::Unmodelled(other),
        }
    }
}

/// An indexed view's indexes and which is clustered, or why the view cannot be
/// managed: the first index the model cannot hold (DEC-2329.3).
///
/// The view is inventoried whole rather than managed without the index, since
/// restating a managed view drops every index it has and would silently take
/// the one the model could not hold with them. The same refusals a table's
/// index gets: disabled, `IGNORE_DUP_KEY`, partitioned, a kind that is not a
/// rowstore B-tree; and a filter, which a view's index cannot have.
fn indexed_view(
    raw: &RawCatalog,
    object_id: i32,
) -> Result<
    (
        BTreeMap<pbps_model::ObjectLocalName, Index>,
        Option<pbps_model::ObjectLocalName>,
    ),
    String,
> {
    let mut indexes: BTreeMap<pbps_model::ObjectLocalName, Index> = BTreeMap::new();
    let mut clustered = None;
    for i in raw
        .index_columns
        .iter()
        .filter(|i| i.object_id == object_id)
    {
        let name = i.index_name.shown();
        let why = |what: &str| format!("its index `{name}` {what}, which pbps cannot reproduce");
        if i.is_disabled {
            return Err(why("is disabled"));
        }
        if i.is_unique && i.ignore_dup_key {
            return Err(why("has IGNORE_DUP_KEY"));
        }
        if let Some(gap) = placement_gap(i.placement) {
            return Err(why(gap));
        }
        if i.filter.is_some() {
            return Err(why("is filtered"));
        }
        if let IndexKind::Unmodelled(code) = i.kind {
            return Err(why(&format!("is {}", index_type_name(code))));
        }
        if i.kind == IndexKind::Clustered {
            clustered = Some(i.index_name.clone());
        }
        let index = indexes
            .entry(i.index_name.clone())
            .or_insert_with(|| Index {
                columns: Vec::new(),
                include: Vec::new(),
                unique: i.is_unique,
                filter: None,
                method: Default::default(),
                storage_parameters: Default::default(),
                filegroup: None,
            });
        if i.is_included {
            index.include.push(i.column.clone().into());
        } else {
            index.columns.push(IndexColumn {
                key: pbps_model::IndexKey::Column(i.column.clone().into()),
                descending: i.is_descending,
                opclass: None,
                collation: None,
                opclass_parameters: Default::default(),
            });
        }
    }
    Ok((indexes, clustered))
}

/// Whether the reader leaves this clustered index out. A unique one with
/// unmodelled write behavior is left out by the rule every unique index
/// follows; a disabled one of any kind is too, because disabling the
/// clustered index makes the table's rows unreadable, and a declaration has no
/// way to say so (#1178). A clustered index on a partition scheme is not a
/// case of this: its table's rows sit there, so the whole table is left out
/// (DEC-1227.1).
fn clustered_index_left_out(i: &RawIndexColumn) -> bool {
    i.is_disabled || (i.is_unique && i.ignore_dup_key)
}

/// Why a data space is one no declaration can hold, where it is. The words
/// serve a view's index and a table's key or index alike.
fn placement_gap(placement: Placement) -> Option<&'static str> {
    match placement {
        Placement::Filegroup | Placement::OffDefaultFilegroup => None,
        Placement::PartitionScheme => Some("is on a partition scheme"),
        Placement::Unreadable => Some("has a storage placement that cannot be read"),
    }
}

/// The limitation for a key or index that sits on a data space of its own the
/// declarations cannot hold, on a table whose base rows they can (DEC-1227.1).
/// Bootstrap would build it without that placement.
fn member_placement_limitation(
    table: &str,
    kind: &str,
    name: &pbps_model::ObjectLocalName,
    placement: Placement,
) -> Option<String> {
    placement_gap(placement).map(|gap| {
        format!(
            "{table}: {kind} `{}` {gap}, which the declarations cannot hold; bootstrap would \
             build it without that placement, so it was left out of the declarations",
            name.shown(),
        )
    })
}

/// How an unmodelled index type is named to the operator.
///
/// The codes are `sys.indexes.type`. An unrecognised one is reported by number
/// rather than guessed at: the operator can look it up, and a wrong name would
/// send them after the wrong object.
fn index_type_name(code: u8) -> String {
    match code {
        1 => "clustered".to_owned(),
        3 => "an XML index".to_owned(),
        4 => "a spatial index".to_owned(),
        5 => "a clustered columnstore index".to_owned(),
        6 => "a nonclustered columnstore index".to_owned(),
        7 => "a hash index".to_owned(),
        other => format!("of `sys.indexes.type` {other}"),
    }
}

/// One column of an index that is not backing a PK or UNIQUE constraint.
#[derive(Debug, Clone)]
pub struct RawIndexColumn {
    pub is_disabled: bool,
    pub ignore_dup_key: bool,
    pub object_id: i32,
    pub index_name: pbps_model::ObjectLocalName,
    pub is_unique: bool,
    pub kind: IndexKind,
    pub filter: Option<String>,
    pub column: String,
    pub is_included: bool,
    pub is_descending: bool,
    /// The data space of the index itself; see [`RawKeyColumn`].
    pub placement: Placement,
    pub filegroup: Option<String>,
}

/// One view, procedure, function or trigger, as `sys.objects` and
/// `sys.sql_modules` report it (ADR-0002).
#[derive(Debug, Clone)]
pub struct RawModule {
    pub object_id: i32,
    /// A trigger's parent object ID; zero-valued catalog parents are absent.
    pub parent_object_id: Option<i32>,
    pub schema: String,
    pub name: String,
    pub kind: ModuleKind,
    /// The definition as stored — the whole `CREATE ...` text, verbatim.
    ///
    /// `None` for a CLR object and for one created `WITH ENCRYPTION`: neither
    /// has a readable definition, and neither can be managed.
    pub definition: Option<String>,
    /// A trigger's table, as `(schema, table)`.
    pub parent: Option<(String, String)>,
    /// `sys.sql_modules.is_schema_bound`: the catalog's own answer, which the
    /// text of a view's header must agree with before the view is managed
    /// (the word in a definition is no proof of the clause, DEC-1431.1).
    pub schema_bound: bool,
    /// A CLR object (`PC`, `FS`, `FT`): its body is an assembly, not text.
    pub clr: bool,
    /// Views, inline table-valued functions and schema-bound modules require
    /// referenced objects at creation. Non-schema-bound scalar and multi-
    /// statement table-valued functions permit deferred table resolution.
    pub requires_bound_references: bool,
    /// Whether the module was created with `QUOTED_IDENTIFIER` and `ANSI_NULLS`
    /// both ON, which is what a `CREATE OR ALTER` sent by pbps will run under.
    ///
    /// SQL Server persists these two with the module and re-applies them on
    /// every execution, so a module created with either OFF behaves differently
    /// from the same text recreated by pbps — double-quoted tokens become string
    /// literals, or `= NULL` starts matching rows. The model has nowhere to keep
    /// them (they are options, not definition), so such a module is inventoried
    /// rather than claimed to round-trip (ADR-0002).
    pub default_set_options: bool,
}

/// One resolved same-database dependency from `sys.sql_expression_dependencies`.
#[derive(Debug, Clone)]
pub struct RawObjectDependency {
    pub referencing_object_id: i32,
    pub referenced_object_id: i32,
}

/// One user-defined database role, as `sys.database_principals` reports it
/// (ADR-0005).
#[derive(Debug, Clone)]
pub struct RawRole {
    pub name: pbps_model::RoleName,
}

/// What a permission is on, as far as the catalog could name it.
///
/// A class 1 or class 3 row whose joined name came back NULL used to be
/// dropped, on the reading that it was a dropped object's orphaned row. There
/// is a second reading, and it is the common one: `sys.objects` and
/// `sys.schemas` are subject to metadata visibility, so an object the
/// connected principal holds nothing on — or has `DENY VIEW DEFINITION` on —
/// yields a NULL name while its `sys.database_permissions` row still arrives.
/// The grant exists and is being read; only its securable cannot be named. Read
/// as an absence, `pull` wrote a role narrower than the database holds and the
/// next `plan` proposed a `REVOKE` of a permission nobody removed — absent,
/// empty and unreadable being three different things.
///
/// Neither reading can be told from the other in the joined row, and neither
/// changes what the tool may do: a securable it cannot name is one it cannot
/// compare, so it is reported rather than dropped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Securable {
    /// Class 1: an object, in the schema that owns it.
    Object { schema: String, name: String },
    /// Class 3: a schema.
    Schema(String),
    /// Class 1 or 3 whose name the connection could not read.
    Unreadable,
    /// A class with no name to read: the database itself, and the classes the
    /// model does not hold (a type, an assembly, another principal).
    Unnamed,
}

/// One permission row of `sys.database_permissions` granted to a role, on an
/// object or a schema.
#[derive(Debug, Clone)]
pub struct RawPermission {
    pub role: pbps_model::RoleName,
    /// `sys.database_permissions.class`: 1 for an object, 3 for a schema, 0
    /// for the database itself, and the rest for classes the model does not
    /// hold (a type, an assembly, another principal, ...).
    pub class: u8,
    /// The catalog's own name for the class (`DATABASE`, `OBJECT_OR_COLUMN`,
    /// `TYPE`), for the report of one the model does not hold.
    pub class_desc: String,
    /// The permission name as the catalog spells it (`SELECT`, `VIEW
    /// DEFINITION`).
    pub permission: String,
    /// `G` granted, `W` granted with grant option, `D` denied, `R` revoked.
    pub state: String,
    /// What the permission is on, as far as the catalog could name it.
    pub securable: Securable,
    /// `sys.database_permissions.minor_id`: non-zero for a column-level
    /// permission, which the model does not hold.
    pub minor_id: i32,
}

/// Maps `sys.objects.type` codes onto the model's kinds.
///
/// Returns `None` for anything that is not a module, so an unknown code is
/// skipped rather than mislabelled.
pub fn kind_from_type_code(code: &str) -> Option<ModuleKind> {
    match code.trim() {
        "V" => Some(ModuleKind::View),
        "P" | "PC" => Some(ModuleKind::Procedure),
        "FN" | "IF" | "TF" | "FS" | "FT" => Some(ModuleKind::Function),
        "TR" => Some(ModuleKind::Trigger),
        _ => None,
    }
}

pub use pbps_model::ModuleKind;

/// Everything read from one database.
#[derive(Debug, Clone, Default)]
pub struct RawCatalog {
    pub tables: Vec<RawTable>,
    pub columns: Vec<RawColumn>,
    pub key_columns: Vec<RawKeyColumn>,
    pub foreign_key_columns: Vec<RawForeignKeyColumn>,
    pub checks: Vec<RawCheck>,
    pub check_columns: Vec<RawCheckColumn>,
    pub read_columns: Vec<RawReadColumn>,
    pub index_columns: Vec<RawIndexColumn>,
    pub modules: Vec<RawModule>,
    pub object_dependencies: Vec<RawObjectDependency>,
    pub roles: Vec<RawRole>,
    pub permissions: Vec<RawPermission>,
    /// `DATABASEPROPERTYEX(DB_NAME(), 'Collation')` of the connected
    /// (source) database, read once. The baseline [`RawColumn::collation`] is
    /// measured against — the source's own default, not any explicit
    /// `COLLATE` and not every collated column (DECISIONS 443): a character
    /// column with no explicit `COLLATE` inherits exactly this name, so a
    /// column whose collation differs from it needs an object-level
    /// limitation. A matching collation, explicit or inherited, is
    /// indistinguishable in the catalog and, emitting no `COLLATE` clause, is
    /// reproduced for free *onto a database whose own default is this same
    /// name*. A database-level warning names this default whenever character
    /// columns exist, because the declarations cannot carry it to a target.
    pub database_collation: String,
    /// What the census read: objects of kinds the model does not hold (#2794).
    pub census: Vec<crate::census::RawCensusObject>,
    /// Whether the census was read by a login without database `VIEW DEFINITION`,
    /// which sees only what it may and is told nothing about the rest. False
    /// where nothing was read, so an assembled catalog says nothing by default.
    pub census_view_hidden: bool,
}

fn push_limitation(
    warnings: &mut Vec<String>,
    limitations: &mut Vec<Limitation>,
    table: Option<&TableName>,
    detail: String,
) {
    let target = table.map(|table| LimitationTarget::Relation(table.clone()));
    record_limitation(warnings, limitations, target, detail);
}

/// Splits a stored definition back into the body a declaration carries.
///
/// # Why this is not parsing SQL
///
/// It reads exactly as far as the emitter writes and no further: the
/// `CREATE [OR ALTER] <kind> <name>` prefix, plus a view's `AS` and a trigger's
/// `ON <table>`. Everything after that is returned untouched. For anything pbps
/// wrote the round trip is exact, because [`crate::emit::module_definition`]
/// produced that prefix; for a hand-written module it is a best-effort read,
/// and when the scan meets something it cannot account for it returns `None`
/// rather than guessing — the module is then reported as unmanaged, which is
/// the rule `pull` already follows for everything it cannot express.
///
/// A view's `WITH SCHEMABINDING` is the one option between its name and `AS`
/// that [`pbps_model::ModuleOptions::schemabinding`] keeps, and the third element says
/// it was there (DEC-2329.1). Any other option (`VIEW_METADATA`, `ENCRYPTION`),
/// alone or beside it, is a case the model cannot hold: dropping it silently
/// would have the next apply recreate the view *without* it — a change nobody
/// asked for, in the one direction that removes a guarantee.
/// `has_parent` says whether the catalog can supply the trigger's target. When
/// it can, an unqualified `ON customer` is no obstacle: the schema the text
/// omits is exactly what `sys.objects` records, and `assemble` substitutes it.
/// Refusing there would inventory as unmanageable the commonest spelling of a
/// perfectly reproducible trigger.
pub fn split_module(
    kind: ModuleKind,
    stored: &str,
    has_parent: bool,
) -> Option<(Option<TableName>, String, bool)> {
    let s = stored;
    let mut i = keyword(s, 0, "create")?;
    // `OR ALTER` is optional: pbps emits it, a hand-written module has not.
    if let Some(next) = keyword(s, i, "or") {
        i = keyword(s, next, "alter")?;
    }
    i = keyword_prefix(
        s,
        i,
        match kind {
            ModuleKind::View => "view",
            ModuleKind::Procedure => "proc",
            ModuleKind::Function => "function",
            ModuleKind::Trigger => "trigger",
        },
    )?;

    let (_, after_name) = qualified_name(s, skip_ws(s, i))?;
    let mut i = skip_ws(s, after_name);

    match kind {
        ModuleKind::View => {
            // `WITH SCHEMABINDING` is the one option the model holds. Anything
            // else here, or after it, is one it cannot: `?` refuses.
            let (bound, at) = match keyword(s, i, "with") {
                Some(after_with) => (
                    true,
                    keyword(s, keyword(s, after_with, "schemabinding")?, "as")?,
                ),
                None => (false, keyword(s, i, "as")?),
            };
            Some((None, s[at..].trim().to_owned(), bound))
        }
        ModuleKind::Trigger => {
            i = keyword(s, i, "on")?;
            let (table, after) = qualified_name(s, skip_ws(s, i))?;
            let on = match table.as_slice() {
                [schema, name] => Some(TableName::new(schema.clone(), name.clone())),
                // An unqualified table means the default schema of whoever
                // created it, which the definition text does not record — so it
                // is readable only when the catalog can answer instead.
                [_] if has_parent => None,
                _ => return None,
            };
            Some((on, s[after..].trim().to_owned(), false))
        }
        ModuleKind::Procedure | ModuleKind::Function => {
            Some((None, s[after_name..].trim().to_owned(), false))
        }
    }
}

/// Whether a function header enables schema binding. Reuse the module
/// reader's name scanner after the dialect blanks literals and comments:
/// an option is not a quoted identifier, a parameter, or body text.
pub(crate) fn function_is_schema_bound(definition: &str) -> bool {
    use pbps_dialect::Dialect;

    let lexicon = crate::Mssql.lexicon();
    let code = lexicon.code_only(definition);
    let continues = lexicon.identifier_continues;
    let (mut at, mut depth) = (0, 0usize);
    let (mut options, mut option_start, mut execute) = (false, false, false);
    while at < code.len() {
        at = skip_ws(&code, at);
        let Some(ch) = code[at..].chars().next() else {
            break;
        };
        if let Some((parts, end)) = qualified_name(&code, at) {
            let bare = !matches!(ch, '[' | '"')
                && parts.len() == 1
                && !code[..at].chars().next_back().is_some_and(continues)
                && !code[end..].chars().next().is_some_and(continues);
            if depth == 0 && bare {
                let word = &parts[0];
                if word.eq_ignore_ascii_case("as") {
                    if !execute {
                        return false;
                    }
                    // EXECUTE AS is an option, not the start of the body.
                    execute = false;
                } else if word.eq_ignore_ascii_case("with") {
                    options = true;
                    option_start = true;
                } else if options && option_start && word.eq_ignore_ascii_case("schemabinding") {
                    return true;
                } else {
                    execute = options && word.eq_ignore_ascii_case("execute");
                    option_start = false;
                }
            }
            at = end;
        } else {
            match ch {
                '(' => depth += 1,
                ')' => depth = depth.saturating_sub(1),
                ',' if depth == 0 && options => option_start = true,
                _ => {}
            }
            at += ch.len_utf8();
        }
    }
    false
}

/// Whitespace plus the two comment forms, which may sit anywhere the emitter's
/// prefix has a gap.
fn skip_ws(s: &str, mut i: usize) -> usize {
    loop {
        let rest = &s[i..];
        let trimmed = rest.trim_start();
        i = s.len() - trimmed.len();
        if trimmed.starts_with("--") {
            // A bare carriage return ends a line comment on this engine, not
            // just a line feed (PITFALLS, "A comment ends at a carriage
            // return"). Waiting for `\n` alone swallowed the rest of a
            // CR-terminated header, so the `AS` was never found and a module
            // that reads perfectly well was inventoried as unmanageable.
            i += trimmed.find(['\n', '\r']).map_or(trimmed.len(), |n| n + 1);
            continue;
        }
        if trimmed.starts_with("/*") {
            // `trimmed` starts with `/*`, so offset 0 is an opener; the offset
            // returned is the comment's length, both delimiters included.
            match pbps_dialect::closing_block_comment(trimmed, 0) {
                Some(end) => i += end,
                None => return s.len(),
            }
            continue;
        }
        return i;
    }
}

/// Matches one keyword case-insensitively, skipping whatever whitespace and
/// comments precede it, and returns the offset just after it.
///
/// A keyword has to end at a word boundary, or `VIEWS` would match `VIEW` and
/// the split would take the rest of a word for the object's name.
fn keyword(s: &str, i: usize, word: &str) -> Option<usize> {
    let i = skip_ws(s, i);
    let rest = &s[i..];
    if rest.len() < word.len() || !rest[..word.len()].eq_ignore_ascii_case(word) {
        return None;
    }
    let after = i + word.len();
    match s[after..].chars().next() {
        Some(c) if c.is_alphanumeric() || c == '_' => None,
        _ => Some(after),
    }
}

/// As [`keyword`], but the word may continue: `PROC` is a legal abbreviation of
/// `PROCEDURE`, and both have to be accepted from a hand-written module.
fn keyword_prefix(s: &str, i: usize, prefix: &str) -> Option<usize> {
    let i = skip_ws(s, i);
    let rest = &s[i..];
    if rest.len() < prefix.len() || !rest[..prefix.len()].eq_ignore_ascii_case(prefix) {
        return None;
    }
    Some(skip_word_tail(s, i + prefix.len()))
}

/// Steps over whatever is left of an identifier-shaped word.
fn skip_word_tail(s: &str, i: usize) -> usize {
    s[i..]
        .find(|c: char| !(c.is_alphanumeric() || c == '_'))
        .map_or(s.len(), |n| i + n)
}

/// Reads `a`, `a.b` or `[a].[b]`, returning the parts and the offset after.
fn qualified_name(s: &str, mut i: usize) -> Option<(Vec<String>, usize)> {
    let mut parts = Vec::new();
    loop {
        let rest = &s[i..];
        // `"name"` is the ANSI spelling of `[name]` and means the same thing
        // under QUOTED_IDENTIFIER ON, which is the only setting pbps manages
        // (see `RawModule::default_set_options`). Refusing it would inventory a
        // perfectly reproducible module as unmanageable over a choice of quote.
        let quoted = rest
            .strip_prefix('[')
            .map(|r| (r, ']'))
            .or_else(|| rest.strip_prefix('"').map(|r| (r, '"')));
        if let Some((stripped, close)) = quoted {
            // A doubled closing character is an escaped one inside the name.
            let mut part = String::new();
            let mut chars = stripped.char_indices();
            let end = loop {
                let (at, ch) = chars.next()?;
                if ch == close {
                    match stripped[at + ch.len_utf8()..].starts_with(close) {
                        true => {
                            part.push(close);
                            chars.next();
                        }
                        false => break at,
                    }
                } else {
                    part.push(ch);
                }
            };
            parts.push(part);
            i += end + 1 + close.len_utf8();
        } else {
            let end = rest
                .find(|c: char| !(c.is_alphanumeric() || c == '_' || c == '@' || c == '#'))
                .unwrap_or(rest.len());
            if end == 0 {
                return None;
            }
            parts.push(rest[..end].to_owned());
            i += end;
        }
        let after_part = i;
        let j = skip_ws(s, i);
        if s[j..].starts_with('.') {
            i = skip_ws(s, j + 1);
            continue;
        }
        return Some((parts, after_part));
    }
}

/// Rebuilds the declared type from what the catalog stores.
///
/// The catalog does not keep the spelling the user wrote; it keeps the type id
/// plus lengths. This mapping plus [`types::normalize`] is what makes a pulled
/// schema comparable with a declared one.
fn column_type(c: &RawColumn) -> Result<ColumnType, DialectError> {
    catalog_column_type(&c.type_name, c.max_length, c.precision, c.scale)
}

pub(crate) fn catalog_column_type(
    name: &str,
    max_length: i16,
    precision: u8,
    scale: u8,
) -> Result<ColumnType, DialectError> {
    let name = name.to_ascii_lowercase();
    let ty = match name.as_str() {
        // max_length is bytes; the n-types store UTF-16, two bytes a character.
        "nchar" | "nvarchar" => {
            if max_length == -1 {
                ColumnType::new(name, vec![TypeArg::Max])
            } else {
                ColumnType::new(name, vec![TypeArg::Int(i64::from(max_length) / 2)])
            }
        }
        "char" | "varchar" | "binary" | "varbinary" => {
            if max_length == -1 {
                ColumnType::new(name, vec![TypeArg::Max])
            } else {
                ColumnType::new(name, vec![TypeArg::Int(i64::from(max_length))])
            }
        }
        "decimal" | "numeric" => ColumnType::new(
            name,
            vec![
                TypeArg::Int(i64::from(precision)),
                TypeArg::Int(i64::from(scale)),
            ],
        ),
        "datetime2" | "datetimeoffset" | "time" => {
            ColumnType::new(name, vec![TypeArg::Int(i64::from(scale))])
        }
        _ => ColumnType::simple(name),
    };
    types::normalize(&ty)
}

/// Strips the parentheses the engine wraps around stored expressions.
///
/// A default declared as `0` is stored as `((0))`; a filter declared as
/// `a IS NOT NULL` comes back `([a] IS NOT NULL)`. Only *whole-string balanced*
/// pairs are removed, so `(a) AND (b)` is untouched — peeling that would change
/// its meaning.
pub fn strip_stored_parens(s: &str) -> &str {
    let mut s = s.trim();
    while s.starts_with('(') && s.ends_with(')') {
        let inner = &s[1..s.len() - 1];
        let mut depth = 0i32;
        // The outer pair is removable only if it closes at the very end.
        if inner.chars().all(|ch| {
            match ch {
                '(' => depth += 1,
                ')' => depth -= 1,
                _ => {}
            }
            depth >= 0
        }) && depth == 0
        {
            s = inner.trim();
        } else {
            break;
        }
    }
    s
}

fn action(code: u8) -> ReferentialAction {
    match code {
        1 => ReferentialAction::Cascade,
        2 => ReferentialAction::SetNull,
        3 => ReferentialAction::SetDefault,
        _ => ReferentialAction::NoAction,
    }
}

/// Generic over how an edge is held so that a test can count every read of
/// one: production passes `&RawObjectDependency`, and the regression passes a
/// wrapper whose dereference is counted. Counting only iterator pulls missed
/// an implementation that collected the edges once and rescanned them (#579).
fn extend_unavailable_modules<D: std::ops::Deref<Target = RawObjectDependency>>(
    modules: &[RawModule],
    dependencies: impl IntoIterator<Item = D>,
    unavailable: &mut BTreeSet<i32>,
) {
    let bound: BTreeSet<_> = modules
        .iter()
        .filter(|module| module.requires_bound_references)
        .map(|module| module.object_id)
        .collect();
    let mut dependents: BTreeMap<i32, Vec<i32>> = BTreeMap::new();
    for dependency in dependencies {
        let RawObjectDependency {
            referencing_object_id,
            referenced_object_id,
        } = *dependency;
        if bound.contains(&referencing_object_id) {
            dependents
                .entry(referenced_object_id)
                .or_default()
                .push(referencing_object_id);
        }
    }

    // Follow reverse edges from omitted objects, so catalog order cannot make
    // a long chain rescan every module and edge. Only newly unavailable IDs
    // enter the worklist; cycles and shared dependencies are visited once.
    let mut pending: Vec<_> = unavailable.iter().copied().collect();
    while let Some(object_id) = pending.pop() {
        if let Some(modules) = dependents.remove(&object_id) {
            for module in modules {
                if unavailable.insert(module) {
                    pending.push(module);
                }
            }
        }
    }
}

/// The left-out columns an object is over, as its limitation names them:
/// "column `m`", or "columns `a`, `m`".
fn left_out_columns_phrase(columns: &BTreeSet<&str>) -> String {
    let list = columns
        .iter()
        .map(|c| format!("`{c}`"))
        .collect::<Vec<_>>()
        .join(", ");
    if columns.len() == 1 {
        format!("column {list}")
    } else {
        format!("columns {list}")
    }
}

/// Why a table's base rows cannot be declared, where they cannot (DEC-1227.1):
/// they sit on a partition scheme, which no declaration holds, so bootstrap
/// would build the table unpartitioned. The whole table goes, not just the
/// object holding them, because a heap or key declared in its place is a
/// different table; the reason names that object, then any key or index of
/// the table that sits on a scheme of its own, so each is reported even
/// though the loops below never reach an omitted table.
/// How a table left out for its placement is named to its dependents; the two
/// differ because a scheme is established and an unreadable placement is not.
const PARTITIONED_TABLE: &str = "partitioned table";
const UNREADABLE_TABLE: &str = "table whose storage placement cannot be read";

fn base_obstacle(raw: &RawCatalog, t: &RawTable) -> Option<(&'static str, String)> {
    let also: BTreeSet<String> = raw
        .key_columns
        .iter()
        .filter(|k| k.object_id == t.object_id && k.placement == Placement::PartitionScheme)
        .map(|k| {
            let kind = if k.is_primary {
                "primary key"
            } else {
                "unique constraint"
            };
            (
                k.constraint_name.clone(),
                format!("{kind} `{}`", k.constraint_name.shown()),
            )
        })
        .chain(
            raw.index_columns
                .iter()
                .filter(|i| i.object_id == t.object_id && i.placement == Placement::PartitionScheme)
                .map(|i| {
                    (
                        i.index_name.clone(),
                        format!("index `{}`", i.index_name.shown()),
                    )
                }),
        )
        .filter(|(name, _)| t.base.name.as_ref() != Some(name))
        .map(|(_, what)| what)
        .collect();
    let also = if also.is_empty() {
        String::new()
    } else {
        format!(
            "; also on a partition scheme: {}",
            also.into_iter().collect::<Vec<_>>().join(", ")
        )
    };
    match t.base.placement {
        Placement::Filegroup | Placement::OffDefaultFilegroup => None,
        Placement::PartitionScheme => Some((
            PARTITIONED_TABLE,
            format!(
                "its rows are on a partition scheme ({}), which the declarations cannot hold, \
                 and bootstrap would build the table unpartitioned{also}",
                t.base.owner(),
            ),
        )),
        // Not a partitioned table: it is unknown whether it is one, and a
        // dependent's reason must not claim it is (#1227).
        Placement::Unreadable => Some((
            UNREADABLE_TABLE,
            format!(
                "where its rows are stored cannot be read, so it cannot be told whether they \
                 are on a partition scheme{also}"
            ),
        )),
    }
}

/// The one notice for a declared table whose history table sits on a filegroup
/// that is not the database's default (DEC-1227.1). The table's own rows, keys
/// and indexes are declared with their filegroup (DEC-2813.1) and draw none;
/// the history table is built by the engine and the declarations hold no
/// placement for it, so a bootstrap places it on the target's default.
fn filegroup_notice(raw: &RawCatalog, id: i32, table: &TableName) -> Option<String> {
    let current = raw.tables.iter().find(|t| t.object_id == id)?;
    let history = current
        .history_table_id
        .filter(|_| current.temporal_type == 2)
        .and_then(|h| raw.tables.iter().find(|t| t.object_id == h))?;
    if history.base.placement == Placement::OffDefaultFilegroup
        || raw.index_columns.iter().any(|i| {
            i.object_id == history.object_id && i.placement == Placement::OffDefaultFilegroup
        })
    {
        return Some(filegroup_message(
            &table.shown().to_string(),
            &["its history table".to_owned()],
        ));
    }
    None
}

/// What a nonclustered key or index writes as its `filegroup` (DEC-2813.1):
/// none where it sits where its table's rows do, which is where the engine
/// puts an object that names no filegroup, and its own name otherwise. The
/// clustered object is the table's rows, so it always agrees with them.
///
/// "Where its rows are" is the same filegroup, and both names come from the
/// one catalog, which spells a filegroup one way under every collation. So
/// they are compared exactly: on a case-sensitive database `fgx` and `FGX` are
/// two filegroups, and folding them would drop an index's placement, which a
/// later rebuild would then move onto the table's.
fn own_filegroup(own: &Option<String>, rows: Option<&String>) -> Option<pbps_model::Filegroup> {
    let own = own.as_deref()?;
    match rows {
        Some(rows) if rows == own => None,
        _ => Some(pbps_model::Filegroup::new(own)),
    }
}

/// The one wording of the notice, for a table and for a view alike.
fn filegroup_message(object: &str, what: &[String]) -> String {
    format!(
        "{object}: {} {} on a filegroup other than the database's default; the declarations do \
         not hold a filegroup, so a bootstrap places {} on the target's default filegroup",
        what.join(", "),
        if what.len() == 1 { "sits" } else { "sit" },
        if what.len() == 1 { "it" } else { "them" },
    )
}

/// Assembles the raw catalog rows into a [`Schema`].
///
/// Rows referring to an object id that is not in `tables` are ignored: the
/// queries fetch the whole database, and the table list is what defines the
/// managed set.
pub fn assemble(raw: &RawCatalog) -> Pulled {
    let mut warnings = Vec::new();
    let mut onboarding_notices = Vec::new();
    let mut unexpressible: Vec<Unexpressible> = Vec::new();
    let mut limitations = Vec::new();
    let mut names: BTreeMap<i32, TableName> = BTreeMap::new();
    let mut tables: BTreeMap<i32, Table> = BTreeMap::new();
    // Tables left out for what they are rather than for their columns, with
    // the words a dependent's limitation uses for them.
    let mut omitted_tables: BTreeMap<TableName, &str> = BTreeMap::new();
    let mut unavailable_object_ids = BTreeSet::new();
    // The ledger views of omitted ledger tables, so each is inventoried as
    // what it is rather than as a view that happens to depend on one.
    let mut ledger_views = BTreeSet::new();
    // A system-versioned table and its history are one table of the model
    // (#1176, DEC-1176.1); this says which pairs and periods are read, and
    // why each other one stays out.
    let temporal = temporal_tables(raw);
    let histories: BTreeMap<i32, &RawTable> = raw
        .tables
        .iter()
        .filter(|t| t.temporal_type == 2)
        .filter_map(|t| t.history_table_id.map(|h| (h, t)))
        .collect();

    for t in &raw.tables {
        // The engine maintains a ledger table's hidden GENERATED ALWAYS
        // columns, its history table and its ledger view, and refuses the
        // writes an append-only one forbids. Declared as ordinary, bootstrap
        // creates a plain table and those guarantees vanish without a word.
        // A dropped ledger table is kept by the engine for verification and is
        // no table a project declares.
        if t.ledger_type != 0 || t.is_dropped_ledger_table {
            let name = TableName::new(t.schema.clone(), t.name.clone());
            omitted_tables.insert(name.clone(), "ledger table");
            unavailable_object_ids.insert(t.object_id);
            ledger_views.extend(t.ledger_view_id);
            let what = if t.is_dropped_ledger_table {
                format!(
                    "a dropped ledger table SQL Server retains ({})",
                    ledger_type_name(t.ledger_type)
                )
            } else {
                ledger_type_name(t.ledger_type)
            };
            push_limitation(
                &mut warnings,
                &mut limitations,
                Some(&name),
                format!(
                    "{name}: {what}, which pbps cannot express; the table, its history table and its ledger view were left out of the declarations",
                    name = name.shown()
                ),
            );
            continue;
        }
        let name = TableName::new(t.schema.clone(), t.name.clone());
        // A history is part of its table, never a table of its own. A module
        // bound to it stays out with the rest of the closure: it would name a
        // table no declaration lists.
        if t.temporal_type == 1 {
            unavailable_object_ids.insert(t.object_id);
            let current = histories.get(&t.object_id);
            if current.is_some_and(|c| {
                temporal.get(&c.object_id).is_some_and(Result::is_ok)
                    && base_obstacle(raw, c).is_none()
            }) {
                continue;
            }
            omitted_tables.insert(name.clone(), "temporal history table");
            let why = match current {
                Some(c) => format!(
                    "the history table of {}, which was left out; it was left out with it",
                    TableName::new(c.schema.clone(), c.name.clone()).shown()
                ),
                None => "a history table whose system-versioned table cannot be read; it was \
                         left out of the declarations"
                    .to_owned(),
            };
            push_limitation(
                &mut warnings,
                &mut limitations,
                Some(&name),
                format!("{name}: {why}", name = name.shown()),
            );
            continue;
        }
        // Before the temporal answer, which would otherwise accept a
        // system-versioned table and with it a history that goes with it.
        if let Some((kind, why)) = base_obstacle(raw, t) {
            omitted_tables.insert(name.clone(), kind);
            unavailable_object_ids.insert(t.object_id);
            push_limitation(
                &mut warnings,
                &mut limitations,
                Some(&name),
                format!(
                    "{name}: {why}; the table was left out of the declarations",
                    name = name.shown()
                ),
            );
            continue;
        }
        let mut table = Table::default();
        match temporal.get(&t.object_id) {
            None => {}
            // Declared as ordinary, the table would lose its period, or its
            // history, on bootstrap.
            Some(Err(why)) => {
                omitted_tables.insert(name.clone(), "temporal table");
                unavailable_object_ids.insert(t.object_id);
                push_limitation(
                    &mut warnings,
                    &mut limitations,
                    Some(&name),
                    format!(
                        "{name}: {why}; the table was left out of the declarations",
                        name = name.shown()
                    ),
                );
                continue;
            }
            Some(Ok(st)) => {
                if let Some(v) = &st.versioning
                    && v.history.name == format!("MSSQL_TemporalHistoryFor_{}", t.object_id)
                {
                    onboarding_notices.push(format!(
                        "{name}: SQL Server named its history table {}; the declaration names \
                         it explicitly, so a table created from it keeps this name instead of \
                         another the engine would choose",
                        v.history.shown(),
                        name = name.shown()
                    ));
                }
                table.system_time = Some(st.clone());
            }
        }
        names.insert(t.object_id, name);
        tables.insert(t.object_id, table);
    }
    let name_of = |id: i32, names: &BTreeMap<i32, TableName>| {
        names
            .get(&id)
            .map(|name| name.shown().to_string())
            .unwrap_or_else(|| format!("object {id}"))
    };

    // Grow the unavailable set before assembling either constraints or
    // modules. Both can bind an object that was omitted from the declarations.
    unavailable_object_ids.extend(ledger_views.iter().copied());
    extend_unavailable_modules(
        &raw.modules,
        &raw.object_dependencies,
        &mut unavailable_object_ids,
    );

    // The columns of each table this loop leaves out, by name. A key, index,
    // check or foreign key over one cannot be declared either: validation
    // refuses a declaration that names a column it does not have, so the
    // object goes with its column, by name, rather than taking the whole
    // pulled table down with it (#1438).
    let mut left_out_columns: BTreeMap<i32, BTreeSet<String>> = BTreeMap::new();
    for c in &raw.columns {
        let Some(table) = tables.get_mut(&c.object_id) else {
            continue;
        };
        let table_name = name_of(c.object_id, &names);
        let mut leave_out = || {
            left_out_columns
                .entry(c.object_id)
                .or_default()
                .insert(c.name.clone());
        };

        if c.is_computed {
            // A definition the reader may not see is not an ordinary column
            // and not an empty expression: it stays out, by name (#1174).
            let Some(definition) = &c.computed_definition else {
                push_limitation(
                    &mut warnings,
                    &mut limitations,
                    names.get(&c.object_id),
                    format!(
                        "{table_name}.{}: the computed column's definition cannot be read; it was left out of the declarations",
                        c.name
                    ),
                );
                leave_out();
                continue;
            };
            table.computed.insert(
                c.name.clone().into(),
                pbps_model::ComputedColumn {
                    expression: strip_stored_parens(definition).to_owned(),
                    persisted: c.computed_persisted,
                    // Read back wherever a persisted column is not nullable,
                    // which is also how an expression that is never NULL
                    // reads; only a declared `not_null` is held to it.
                    not_null: c.computed_persisted && !c.is_nullable,
                },
            );
            continue;
        }
        if c.is_user_defined_type {
            push_limitation(
                &mut warnings,
                &mut limitations,
                names.get(&c.object_id),
                format!(
                    "{table_name}.{}: user-defined type `{}` is not supported yet; it was left out of the declarations",
                    c.name, c.type_name
                ),
            );
            leave_out();
            continue;
        }
        let ty = match column_type(c) {
            Ok(t) => t,
            Err(e) => {
                push_limitation(
                    &mut warnings,
                    &mut limitations,
                    names.get(&c.object_id),
                    format!(
                        "{table_name}.{}: {e}; it was left out of the declarations",
                        c.name
                    ),
                );
                leave_out();
                continue;
            }
        };

        // The baseline is the *source* database's own default, not "any
        // explicit COLLATE" or "every collated column" (DECISIONS 443). The
        // catalog cannot tell a collation inherited from the default from the
        // same name spelled out, so a column under the default is declared
        // without one, and follows the default of whichever database it is
        // created in; the onboarding notice below names the source's. Any
        // other collation is declared, so a bootstrap onto a database with
        // another default keeps what `=`, a unique key and an index seek mean
        // on the column (#1175, which replaces the limitation #94 added).
        let collation = c
            .collation
            .as_deref()
            .filter(|collation| *collation != raw.database_collation)
            .map(pbps_model::Collation::new);

        let mut column = Column::new(ty);
        column.collation = collation;
        column.nullable = c.is_nullable;
        let identity = c.identity.map(|(seed, increment)| Identity {
            seed,
            increment,
            options: Default::default(),
        });
        let unavailable_default =
            c.default_constraint
                .as_ref()
                .is_some_and(|(constraint_object_id, _)| {
                    raw.object_dependencies.iter().any(|dependency| {
                        dependency.referencing_object_id == *constraint_object_id
                            && unavailable_object_ids.contains(&dependency.referenced_object_id)
                    })
                });
        if unavailable_default {
            let (_, constraint_name) = c
                .default_constraint
                .as_ref()
                .expect("an unavailable default has a constraint");
            push_limitation(
                &mut warnings,
                &mut limitations,
                names.get(&c.object_id),
                format!(
                    "{table_name}.{}: default constraint `{constraint_name}` depends on an omitted temporal, ledger, partitioned or unreadable-placement object or module; the default was left out too",
                    c.name,
                    constraint_name = constraint_name.shown(),
                ),
            );
        }
        let default = (!unavailable_default)
            .then_some(c.default.as_deref())
            .flatten()
            .map(|d| strip_stored_parens(d).to_owned());
        column.value_source = match (identity, default) {
            (None, None) => pbps_model::ValueSource::None,
            (Some(identity), None) => pbps_model::ValueSource::Identity(identity),
            (None, Some(default)) => pbps_model::ValueSource::Default(default),
            (Some(_), Some(_)) => {
                push_limitation(
                    &mut warnings,
                    &mut limitations,
                    names.get(&c.object_id),
                    format!(
                        "{table_name}.{}: catalog reports both identity and default; no source can be represented faithfully",
                        c.name
                    ),
                );
                pbps_model::ValueSource::None
            }
        };
        table.columns.insert(c.name.clone().into(), column);
    }

    // A computed column that reads a column left out above names a column
    // the pulled table does not have, so its `CREATE TABLE` fails (#2147). It
    // goes too, and is then left out itself, so a key or index over it goes
    // as well. One pass: no computed column can read another (Msg 1759).
    let computed_over_left_out: Vec<&RawReadColumn> = raw
        .read_columns
        .iter()
        .filter(|r| {
            r.reader == ColumnReader::Computed
                && left_out_columns
                    .get(&r.object_id)
                    .is_some_and(|columns| columns.contains(&r.column))
        })
        .collect();
    for r in computed_over_left_out {
        if let Some(table) = tables.get_mut(&r.object_id) {
            table.computed.remove(r.name.as_str());
        }
        if left_out_columns
            .entry(r.object_id)
            .or_default()
            .insert(r.name.clone())
        {
            push_limitation(
                &mut warnings,
                &mut limitations,
                names.get(&r.object_id),
                format!(
                    "{}.{}: the computed column reads column `{}`, which was left out of the declarations; it was left out too",
                    name_of(r.object_id, &names),
                    r.name,
                    r.column
                ),
            );
        }
    }

    // Each key, index, foreign key and check over a column left out above,
    // with the columns, keyed as the loops below dedupe their rows: by owning
    // object and name for the first three, by the constraint's id for a check.
    let over_left_out = |object_id: i32, column: &str| {
        left_out_columns
            .get(&object_id)
            .is_some_and(|columns| columns.contains(column))
    };
    let mut keys_over_left_out: BTreeMap<(i32, pbps_model::ObjectLocalName), BTreeSet<&str>> =
        BTreeMap::new();
    for k in raw
        .key_columns
        .iter()
        .filter(|k| over_left_out(k.object_id, &k.column))
    {
        keys_over_left_out
            .entry((k.object_id, k.constraint_name.clone()))
            .or_default()
            .insert(&k.column);
    }
    let mut indexes_over_left_out: BTreeMap<(i32, pbps_model::ObjectLocalName), BTreeSet<&str>> =
        BTreeMap::new();
    for i in raw
        .index_columns
        .iter()
        .filter(|i| over_left_out(i.object_id, &i.column))
    {
        indexes_over_left_out
            .entry((i.object_id, i.index_name.clone()))
            .or_default()
            .insert(&i.column);
    }
    // A filtered index whose filter alone reads one: its `CREATE INDEX`
    // names a column the pulled table does not have (#2148).
    for r in raw
        .read_columns
        .iter()
        .filter(|r| r.reader == ColumnReader::Filter && over_left_out(r.object_id, &r.column))
    {
        indexes_over_left_out
            .entry((r.object_id, r.name.clone().into()))
            .or_default()
            .insert(&r.column);
    }
    let mut foreign_keys_over_left_out: BTreeMap<
        (i32, pbps_model::ObjectLocalName),
        BTreeSet<&str>,
    > = BTreeMap::new();
    for f in raw
        .foreign_key_columns
        .iter()
        .filter(|f| over_left_out(f.object_id, &f.column))
    {
        foreign_keys_over_left_out
            .entry((f.object_id, f.constraint_name.clone()))
            .or_default()
            .insert(&f.column);
    }
    let check_tables: BTreeMap<i32, i32> = raw
        .checks
        .iter()
        .map(|c| (c.constraint_object_id, c.object_id))
        .collect();
    let mut checks_over_left_out: BTreeMap<i32, BTreeSet<&str>> = BTreeMap::new();
    for c in &raw.check_columns {
        if check_tables
            .get(&c.constraint_object_id)
            .is_some_and(|table| over_left_out(*table, &c.column))
        {
            checks_over_left_out
                .entry(c.constraint_object_id)
                .or_default()
                .insert(&c.column);
        }
    }

    // The tables whose clustered index the loops below leave out. A
    // nonclustered primary key on one of them cannot be declared: absent,
    // the table's layout says the key is clustered, and `heap` says there is
    // no clustered index at all — both are a different table on bootstrap.
    // Asked before the keys, because a key left out takes the foreign keys
    // that reference it with it (#1178).
    let lost_clustered: BTreeMap<i32, pbps_model::ObjectLocalName> = raw
        .key_columns
        .iter()
        .filter(|k| {
            !k.is_primary
                && k.index_type == 1
                && (k.is_disabled
                    || k.ignore_dup_key
                    || keys_over_left_out.contains_key(&(k.object_id, k.constraint_name.clone())))
        })
        .map(|k| (k.object_id, k.constraint_name.clone()))
        .chain(
            raw.index_columns
                .iter()
                .filter(|i| {
                    (i.kind == IndexKind::Clustered
                        && (clustered_index_left_out(i)
                            || indexes_over_left_out
                                .contains_key(&(i.object_id, i.index_name.clone()))))
                        // A clustered columnstore holds the rows too, and is
                        // always left out: declared beside it, a
                        // nonclustered key would read as a heap's (#1209
                        // review).
                        || i.kind == IndexKind::Unmodelled(5)
                })
                .map(|i| (i.object_id, i.index_name.clone())),
        )
        .collect();
    // Which object each table's rows are clustered on, where that is not its
    // primary key, and which tables have a primary key that is not.
    let mut clustered_on: BTreeMap<i32, Clustered> = BTreeMap::new();
    let mut nonclustered_primary: BTreeSet<i32> = BTreeSet::new();

    // What of each declared table sits on a filegroup other than the default:
    // declared as it is, and named in one notice per table (DEC-1227.1).
    // Where each table's rows are, by name, which a key or index is compared to.
    let rows_on: BTreeMap<i32, &String> = raw
        .tables
        .iter()
        .filter_map(|t| Some((t.object_id, t.base.filegroup.as_ref()?)))
        .collect();
    let mut unsupported_keys = BTreeSet::new();
    for k in &raw.key_columns {
        let Some(table) = tables.get_mut(&k.object_id) else {
            continue;
        };
        if let Some(columns) = keys_over_left_out.get(&(k.object_id, k.constraint_name.clone())) {
            if unsupported_keys.insert((k.object_id, k.constraint_name.clone())) {
                let kind = if k.is_primary {
                    "primary key"
                } else {
                    "unique constraint"
                };
                push_limitation(
                    &mut warnings,
                    &mut limitations,
                    names.get(&k.object_id),
                    format!(
                        "{}: {kind} `{}` is over {}, which was left out of the declarations; the {kind} was left out too",
                        name_of(k.object_id, &names),
                        k.constraint_name.shown(),
                        left_out_columns_phrase(columns),
                    ),
                );
            }
            continue;
        }
        if k.is_disabled || k.ignore_dup_key {
            if unsupported_keys.insert((k.object_id, k.constraint_name.clone())) {
                push_limitation(
                    &mut warnings,
                    &mut limitations,
                    names.get(&k.object_id),
                    format!(
                        "{}: key constraint `{}` has unmodelled write behavior (disabled={}, IGNORE_DUP_KEY={}); it was left out of the declarations",
                        name_of(k.object_id, &names),
                        k.constraint_name.shown(),
                        k.is_disabled,
                        k.ignore_dup_key
                    ),
                );
            }
            continue;
        }
        // A key is backed by a rowstore index, clustered (1) or not (2), and
        // the table's `clustered` selector says which (#1178). Any other kind
        // — a hash index on a memory-optimized table — is a key neither
        // keyword spells, and bootstrap would build a different object.
        if !matches!(k.index_type, 1 | 2) {
            if unsupported_keys.insert((k.object_id, k.constraint_name.clone())) {
                let kind = if k.is_primary {
                    "primary key"
                } else {
                    "unique constraint"
                };
                push_limitation(
                    &mut warnings,
                    &mut limitations,
                    names.get(&k.object_id),
                    format!(
                        "{}: {kind} `{}` is backed by an index that is {}; a declaration cannot spell that layout, so it was left out of the declarations",
                        name_of(k.object_id, &names),
                        k.constraint_name.shown(),
                        index_type_name(k.index_type),
                    ),
                );
            }
            continue;
        }
        // The key's own data space, where the table's base rows are
        // declarable (a table whose rows sit on a partition scheme is not
        // assembled at all, DEC-1227.1). Read after the layout checks so a
        // key they already name keeps its reason.
        if let Some(detail) = member_placement_limitation(
            &name_of(k.object_id, &names),
            if k.is_primary {
                "primary key"
            } else {
                "unique constraint"
            },
            &k.constraint_name,
            k.placement,
        ) {
            if unsupported_keys.insert((k.object_id, k.constraint_name.clone())) {
                push_limitation(
                    &mut warnings,
                    &mut limitations,
                    names.get(&k.object_id),
                    detail,
                );
            }
            continue;
        }
        if k.is_primary
            && k.index_type == 2
            && let Some(clustered) = lost_clustered.get(&k.object_id)
        {
            if unsupported_keys.insert((k.object_id, k.constraint_name.clone())) {
                push_limitation(
                    &mut warnings,
                    &mut limitations,
                    names.get(&k.object_id),
                    format!(
                        "{}: primary key `{}` is nonclustered beside the clustered index `{clustered}`, which was left out of the declarations; without it the key's layout cannot be declared, so the key was left out too",
                        name_of(k.object_id, &names),
                        k.constraint_name.shown(),
                        clustered = clustered.shown(),
                    ),
                );
            }
            continue;
        }
        match (k.is_primary, k.index_type) {
            (true, 2) => {
                nonclustered_primary.insert(k.object_id);
            }
            (false, 1) => {
                clustered_on.insert(k.object_id, Clustered::Unique(k.constraint_name.clone()));
            }
            _ => {}
        }
        if k.is_primary {
            let pk = table.primary_key.get_or_insert_with(|| PrimaryKey {
                name: Some(k.constraint_name.clone()),
                columns: Vec::new(),
                storage_parameters: Default::default(),
                filegroup: own_filegroup(&k.filegroup, rows_on.get(&k.object_id).copied()),
            });
            pk.columns.push(k.column.clone().into());
        } else {
            table
                .unique
                .entry(k.constraint_name.clone())
                .or_insert_with(|| UniqueConstraint {
                    columns: Vec::new(),
                    storage_parameters: Default::default(),
                    filegroup: own_filegroup(&k.filegroup, rows_on.get(&k.object_id).copied()),
                })
                .columns
                .push(k.column.clone().into());
        }
    }

    // Before the foreign keys, which read what this pass left out: a foreign key
    // may be bound to a standalone unique index as well as to a key
    // (`key_index_id`), and one bound to an index left out here goes with it
    // rather than being declared against no candidate key (#1199). The set is
    // what this pass recorded, not a second copy of its predicate — the rule
    // DECISIONS 256 set for the PostgreSQL pull.
    let mut unmodelled_indexes = BTreeSet::new();
    for i in &raw.index_columns {
        let Some(table) = tables.get_mut(&i.object_id) else {
            continue;
        };
        if let Some(columns) = indexes_over_left_out.get(&(i.object_id, i.index_name.clone())) {
            if unmodelled_indexes.insert((i.object_id, i.index_name.clone())) {
                let kind = if i.is_unique { "unique index" } else { "index" };
                push_limitation(
                    &mut warnings,
                    &mut limitations,
                    names.get(&i.object_id),
                    format!(
                        "{}: {kind} `{}` is over {}, which was left out of the declarations; the index was left out too",
                        name_of(i.object_id, &names),
                        i.index_name.shown(),
                        left_out_columns_phrase(columns),
                    ),
                );
            }
            continue;
        }
        // Ordinary disabled indexes affect access paths only. Unique indexes
        // change which writes survive, so rebuilding them must not silently
        // enable enforcement or replace IGNORE_DUP_KEY with rejection.
        if i.is_unique && (i.is_disabled || i.ignore_dup_key) {
            if unmodelled_indexes.insert((i.object_id, i.index_name.clone())) {
                push_limitation(
                    &mut warnings,
                    &mut limitations,
                    names.get(&i.object_id),
                    format!(
                        "{}: unique index `{}` has unmodelled write behavior (disabled={}, IGNORE_DUP_KEY={}); it was left out of the declarations",
                        name_of(i.object_id, &names),
                        i.index_name.shown(),
                        i.is_disabled,
                        i.ignore_dup_key
                    ),
                );
            }
            continue;
        }
        if i.kind == IndexKind::Clustered && clustered_index_left_out(i) {
            if unmodelled_indexes.insert((i.object_id, i.index_name.clone())) {
                push_limitation(
                    &mut warnings,
                    &mut limitations,
                    names.get(&i.object_id),
                    format!(
                        "{}: clustered index `{}` is disabled, which leaves the table's rows unreadable until it is rebuilt; a declaration cannot say so, and bootstrap would create it enabled, so it was left out of the declarations",
                        name_of(i.object_id, &names),
                        i.index_name.shown(),
                    ),
                );
            }
            continue;
        }
        if let IndexKind::Unmodelled(code) = i.kind {
            // The model holds a rowstore B-tree index and nothing else;
            // recording any other kind without what makes it that kind would
            // make bootstrap create a different physical object — or, for the
            // kinds `CREATE INDEX` cannot spell at all, a statement the engine
            // rejects.
            let table_name = name_of(i.object_id, &names);
            // One catalog row is returned per index column. Deduplicate those
            // rows by the owning object as well as the index name: SQL Server
            // permits two tables to use the same index name.
            if unmodelled_indexes.insert((i.object_id, i.index_name.clone())) {
                push_limitation(
                    &mut warnings,
                    &mut limitations,
                    names.get(&i.object_id),
                    format!(
                        "{table_name}: index `{}` is {}, which is not modelled yet; it was left out of the declarations",
                        i.index_name.shown(),
                        index_type_name(code)
                    ),
                );
            }
            continue;
        }
        if let Some(detail) = member_placement_limitation(
            &name_of(i.object_id, &names),
            if i.is_unique { "unique index" } else { "index" },
            &i.index_name,
            i.placement,
        ) {
            if unmodelled_indexes.insert((i.object_id, i.index_name.clone())) {
                push_limitation(
                    &mut warnings,
                    &mut limitations,
                    names.get(&i.object_id),
                    detail,
                );
            }
            continue;
        }
        if i.kind == IndexKind::Clustered {
            clustered_on.insert(i.object_id, Clustered::Index(i.index_name.clone()));
        }
        let index = table
            .indexes
            .entry(i.index_name.clone())
            .or_insert_with(|| Index {
                columns: Vec::new(),
                include: Vec::new(),
                unique: i.is_unique,
                filter: i
                    .filter
                    .as_deref()
                    .map(|f| strip_stored_parens(f).to_owned()),
                method: Default::default(),
                storage_parameters: Default::default(),
                filegroup: own_filegroup(&i.filegroup, rows_on.get(&i.object_id).copied()),
            });
        if i.is_included {
            index.include.push(i.column.clone().into());
        } else {
            index.columns.push(IndexColumn {
                key: pbps_model::IndexKey::Column(i.column.clone().into()),
                descending: i.is_descending,
                opclass: None,
                collation: None,
                opclass_parameters: Default::default(),
            });
        }
    }

    let mut unsupported_omitted_foreign_keys = BTreeSet::new();
    let mut unsupported_fk_enforcement = BTreeSet::new();
    for f in &raw.foreign_key_columns {
        if !tables.contains_key(&f.object_id) {
            continue;
        }
        if let Some(columns) =
            foreign_keys_over_left_out.get(&(f.object_id, f.constraint_name.clone()))
        {
            if unsupported_omitted_foreign_keys.insert((f.object_id, f.constraint_name.clone())) {
                push_limitation(
                    &mut warnings,
                    &mut limitations,
                    names.get(&f.object_id),
                    format!(
                        "{}: foreign key `{}` is over {}, which was left out of the declarations; the foreign key was left out too",
                        name_of(f.object_id, &names),
                        f.constraint_name.shown(),
                        left_out_columns_phrase(columns),
                    ),
                );
            }
            continue;
        }
        // Recreating one of these as an ordinary FK would enable or validate
        // enforcement the source did not promise (decision 460). Keep the
        // omission visible to managed-set drift checks, once per composite FK.
        if f.is_disabled || f.is_not_trusted || f.is_not_for_replication {
            if unsupported_fk_enforcement.insert((f.object_id, f.constraint_name.clone())) {
                let states: Vec<_> = [
                    (f.is_disabled, "disabled"),
                    (f.is_not_trusted, "untrusted"),
                    (f.is_not_for_replication, "NOT FOR REPLICATION"),
                ]
                .into_iter()
                .filter_map(|(present, state)| present.then_some(state))
                .collect();
                let table_name = name_of(f.object_id, &names);
                push_limitation(
                    &mut warnings,
                    &mut limitations,
                    names.get(&f.object_id),
                    format!(
                        "{table_name}: foreign key `{}` is {}; these enforcement states are outside the declarations, so the foreign key was left out instead of recreated with different semantics",
                        f.constraint_name.shown(),
                        states.join(", ")
                    ),
                );
            }
            continue;
        }
        let referenced = TableName::new(f.ref_schema.clone(), f.ref_table.clone());
        if let Some((key, kind)) = f.ref_key.as_ref().and_then(|key| {
            let bound = (f.ref_object_id, key.clone());
            if unsupported_keys.contains(&bound) {
                Some((key, "key"))
            } else {
                unmodelled_indexes
                    .contains(&bound)
                    .then_some((key, "unique index"))
            }
        }) {
            if unsupported_omitted_foreign_keys.insert((f.object_id, f.constraint_name.clone())) {
                let table_name = name_of(f.object_id, &names);
                push_limitation(
                    &mut warnings,
                    &mut limitations,
                    names.get(&f.object_id),
                    format!(
                        "{table_name}: foreign key `{}` references {kind} `{key}` of {referenced}, which was left out of the declarations; the foreign key was left out too",
                        f.constraint_name.shown(),
                        referenced = referenced.shown(),
                        key = key.shown(),
                    ),
                );
            }
            continue;
        }
        if let Some(kind) = omitted_tables.get(&referenced) {
            if unsupported_omitted_foreign_keys.insert((f.object_id, f.constraint_name.clone())) {
                let table_name = name_of(f.object_id, &names);
                push_limitation(
                    &mut warnings,
                    &mut limitations,
                    names.get(&f.object_id),
                    format!(
                        "{table_name}: foreign key `{}` references {kind} {referenced}, which is outside the declarations; the foreign key was left out too",
                        f.constraint_name.shown(),
                        referenced = referenced.shown()
                    ),
                );
            }
            continue;
        }
        let table = tables.get_mut(&f.object_id).unwrap();
        let fk = table
            .foreign_keys
            .entry(f.constraint_name.clone())
            .or_insert_with(|| ForeignKey {
                columns: Vec::new(),
                references_table: TableName::new(f.ref_schema.clone(), f.ref_table.clone()),
                references_columns: Vec::new(),
                on_delete: action(f.on_delete),
                on_update: action(f.on_update),
            });
        fk.columns.push(f.column.clone().into());
        fk.references_columns.push(f.ref_column.clone().into());
    }

    for c in &raw.checks {
        let Some(table) = tables.get_mut(&c.object_id) else {
            continue;
        };
        if let Some(columns) = checks_over_left_out.get(&c.constraint_object_id) {
            push_limitation(
                &mut warnings,
                &mut limitations,
                names.get(&c.object_id),
                format!(
                    "{}: check constraint `{}` is over {}, which was left out of the declarations; the check constraint was left out too",
                    name_of(c.object_id, &names),
                    c.name.shown(),
                    left_out_columns_phrase(columns),
                ),
            );
            continue;
        }
        if c.is_disabled || c.is_not_trusted || c.is_not_for_replication {
            push_limitation(
                &mut warnings,
                &mut limitations,
                names.get(&c.object_id),
                format!(
                    "{}: check constraint `{}` has unmodelled enforcement (disabled={}, not_trusted={}, NOT FOR REPLICATION={}); it was left out of the declarations",
                    name_of(c.object_id, &names),
                    c.name.shown(),
                    c.is_disabled,
                    c.is_not_trusted,
                    c.is_not_for_replication
                ),
            );
            continue;
        }
        if raw.object_dependencies.iter().any(|dependency| {
            dependency.referencing_object_id == c.constraint_object_id
                && unavailable_object_ids.contains(&dependency.referenced_object_id)
        }) {
            let table_name = name_of(c.object_id, &names);
            push_limitation(
                &mut warnings,
                &mut limitations,
                names.get(&c.object_id),
                format!(
                    "{table_name}: check constraint `{}` depends on an omitted temporal, ledger, partitioned or unreadable-placement object or module; the check constraint was left out too",
                    c.name.shown()
                ),
            );
            continue;
        }
        table.checks.insert(
            c.name.clone(),
            CheckConstraint {
                expression: strip_stored_parens(&c.definition).to_owned(),
            },
        );
    }

    // This is source context for bootstrapping the emitted declarations, not
    // managed-object drift that would refuse valid same-default deployments
    // (DECISIONS 491). Match the surviving column inventory: omitted temporal
    // tables, unreadable computed columns and UDTs already have their own
    // limitations. A held computed column counts: one of a character type is
    // computed under the database's default collation on whichever database
    // it is bootstrapped onto (#1174). COLUMNS also reads system objects and
    // the ledger, which cannot match.
    if raw.columns.iter().any(|column| {
        column.collation.is_some()
            && tables.get(&column.object_id).is_some_and(|table| {
                table.columns.contains_key(column.name.as_str())
                    || table.computed.contains_key(column.name.as_str())
            })
    }) {
        onboarding_notices.push(format!(
            "source database default collation `{}` is not recorded in the declarations; \
             character columns bootstrapped onto a target with a different default \
             may have different comparison semantics; ensure the target database \
             uses this default before bootstrapping",
            raw.database_collation
        ));
    }

    // The layout, once every key and index is in: another object named as
    // the clustered one, or `heap` for a nonclustered key with none. A
    // clustered key, and a table with neither key nor clustered index, are
    // the default and say nothing.
    for (id, table) in &mut tables {
        table.clustered = match clustered_on.remove(id) {
            Some(owner) => Some(owner),
            None if table.primary_key.is_some() && nonclustered_primary.contains(id) => {
                Some(Clustered::Heap)
            }
            None => None,
        };
    }

    let mut filegroup_notices: BTreeMap<String, String> = BTreeMap::new();
    let mut schema = Schema::default();
    for (id, mut table) in tables {
        // Where the rows are, when that is not the database's default. A base
        // the declarations leave out (a clustered columnstore) has no
        // declaration to carry it (DEC-2813.1).
        if let Some(t) = raw.tables.iter().find(|t| t.object_id == id)
            && t.base.placement == Placement::OffDefaultFilegroup
            && match (&t.base.index_type, &t.base.name) {
                (Some(0), _) => true,
                (Some(1), Some(n)) => {
                    table.primary_key.as_ref().and_then(|k| k.name.as_ref()) == Some(n)
                        || table.unique.contains_key(n)
                        || table.indexes.contains_key(n)
                }
                _ => false,
            }
        {
            table.filegroup = t.base.filegroup.as_deref().map(pbps_model::Filegroup::new);
        }
        // A table whose every column was unsupported must not be declared as an
        // empty table — that would plan the drop of the columns it really has.
        if table.columns.is_empty() {
            let table_name = name_of(id, &names);
            push_limitation(
                &mut warnings,
                &mut limitations,
                names.get(&id),
                format!(
                    "{table_name}: no supported columns remain; the whole table was left out of the declarations"
                ),
            );
            continue;
        }
        let name = names.remove(&id).unwrap();
        if let Some(notice) = filegroup_notice(raw, id, &name) {
            filegroup_notices.insert(name.shown().to_string(), notice);
        }
        schema.tables.insert(name, table);
    }

    // Modules (ADR-0002). Each one either becomes part of the desired state or
    // is inventoried as unmanaged with the reason — never quietly dropped, for
    // the same reason a computed column is not: a module missing from the
    // declarations is a module the next plan would propose destroying.
    let mut unmanaged_modules: Vec<UnmanagedModule> = Vec::new();
    for m in &raw.modules {
        let name = ObjectName::new(m.schema.clone(), m.name.clone());
        let mut unmanageable = |why: &str| {
            unmanaged_modules.push(UnmanagedModule {
                kind: m.kind.as_str(),
                target: LimitationTarget::SharedModule(name.clone()),
                why: why.to_owned(),
            });
        };

        if ledger_views.contains(&m.object_id) {
            unmanageable(
                "it is the ledger view SQL Server maintains for a ledger table, which pbps cannot express",
            );
            continue;
        }
        if unavailable_object_ids.contains(&m.object_id) {
            unmanageable(
                "it has a create-time-bound dependency on a temporal, ledger, partitioned or unreadable-placement table or another omitted module",
            );
            continue;
        }

        // Told apart because the remedy differs: a CLR object is never
        // text, an encrypted module is text the engine will not give back,
        // and a login without VIEW DEFINITION sees NULL for any module.
        let Some(stored) = &m.definition else {
            unmanageable(if m.clr {
                "it is a CLR object, whose body is an assembly and not a definition"
            } else {
                "its definition cannot be read back (created WITH ENCRYPTION, or hidden from this \
                 login by a missing VIEW DEFINITION permission)"
            });
            continue;
        };
        if !m.default_set_options {
            unmanageable(
                "it was created with QUOTED_IDENTIFIER or ANSI_NULLS OFF, which pbps cannot \
                 restate — recreating it would change how it behaves",
            );
            continue;
        }
        let Some((on, definition, schemabinding)) =
            split_module(m.kind, stored, m.parent.is_some())
        else {
            unmanageable(if m.kind == ModuleKind::View && m.schema_bound {
                "it is a schema-bound view that also carries an option pbps cannot hold \
                 (VIEW_METADATA), which recreating it would remove"
            } else {
                "its definition is not of a shape pbps can reproduce (a view with an option \
                 pbps cannot hold, such as VIEW_METADATA, or a trigger on an unqualified table)"
            });
            continue;
        };
        let mut options = pbps_model::ModuleOptions {
            schemabinding,
            ..Default::default()
        };
        if m.kind == ModuleKind::View {
            match indexed_view(raw, m.object_id) {
                Ok((indexes, clustered)) => {
                    options.indexes = indexes;
                    options.clustered = clustered;
                }
                Err(why) => {
                    unmanageable(&why);
                    continue;
                }
            }
        }
        // The header says what the text says; the catalog says what the
        // engine holds. They differ only where the scan misread the header,
        // and a flag taken from the wrong one would be recreated wrongly.
        if m.kind == ModuleKind::View && schemabinding != m.schema_bound {
            unmanageable(
                "its header and `sys.sql_modules.is_schema_bound` disagree about SCHEMABINDING, \
                 so pbps cannot tell which one to reproduce",
            );
            continue;
        }
        // The catalog knows a trigger's table even when the definition text
        // does not qualify it, so the more reliable answer wins.
        let on = m
            .parent
            .as_ref()
            .map(|(s, t)| ObjectName::new(s.clone(), t.clone()))
            .or(on);

        // A trigger declaration requires its parent in the managed schema.
        // Keep the temporal table's dependent trigger in the same inventory
        // instead of writing a declaration that validation cannot load.
        if m.kind == ModuleKind::Trigger
            && (m
                .parent_object_id
                .is_some_and(|parent| unavailable_object_ids.contains(&parent))
                || on
                    .as_ref()
                    .is_some_and(|parent| omitted_tables.contains_key(parent)))
        {
            // A parent left out for its placement is told apart: a scheme is
            // established, an unreadable placement is not, and the reason must
            // not assert the first for the second (DEC-1227.1). Any other
            // parent keeps the list of what pbps cannot express.
            match on.as_ref().and_then(|parent| omitted_tables.get(parent)) {
                Some(&PARTITIONED_TABLE) => unmanageable(
                    "its parent table has its rows on a partition scheme, which pbps cannot express",
                ),
                Some(&UNREADABLE_TABLE) => unmanageable(
                    "its parent table has a storage placement that cannot be read, so pbps cannot tell what it is",
                ),
                _ => unmanageable(
                    "its parent uses system versioning, PERIOD FOR SYSTEM_TIME, the ledger, a partition scheme or a storage placement that cannot be read, or another omitted module, which pbps cannot express",
                ),
            }
            continue;
        }

        // The identity, which for a trigger is its table and its own name
        // (ADR-0009 §1). Nothing on this engine overloads, so no read-back
        // ever carries a signature.
        let id = match (m.kind, &on) {
            (pbps_model::ModuleKind::Trigger, Some(table)) => pbps_model::ModuleId::Trigger {
                on: table.clone(),
                name: name.name.clone(),
            },
            _ => pbps_model::ModuleId::Named(name.clone()),
        };
        // The id crosses a snapshot and a plan as its string form, whose
        // punctuation is structural: `.` separates the parts and `(` opens a
        // signature. A legal quoted identifier may contain either —
        // `[audit.v1]`, `[sales(archive)]` — and such an id would be written
        // faithfully and read back as a *different* module: a trigger on
        // `dbo.audit`, a routine with an argument. Before the typed id that
        // read failed loudly; now it would succeed wrongly, so the round trip
        // is checked here, at the one place engine names enter the model, and
        // a name that does not survive it is inventoried like any other shape
        // the format cannot carry.
        if id
            .raw()
            .to_string()
            .parse::<pbps_model::ModuleId>()
            .as_ref()
            != Ok(&id)
        {
            unmanageable(
                "its name contains a period or a parenthesis, which a declaration cannot spell \
                 (the tool would read it back as a different module)",
            );
            continue;
        }
        // An index of a view on a filegroup other than the default: the
        // declarations hold none, as for a table's (DEC-1227.1). One notice per
        // view, and only for a view that is declared.
        if m.kind == ModuleKind::View {
            let off: BTreeSet<String> = raw
                .index_columns
                .iter()
                .filter(|i| {
                    i.object_id == m.object_id && i.placement == Placement::OffDefaultFilegroup
                })
                .map(|i| format!("index `{}`", i.index_name.shown()))
                .collect();
            if !off.is_empty() {
                let what: Vec<String> = off.into_iter().collect();
                filegroup_notices.insert(
                    name.shown().to_string(),
                    filegroup_message(&name.shown().to_string(), &what),
                );
            }
        }
        schema.modules.insert(
            id,
            Module {
                kind: m.kind,
                // A description lives in the declarations, not in the database;
                // pulling one back is not possible and pretending otherwise
                // would make every pulled module compare unequal.
                description: None,
                definition,
                options,
            },
        );
    }
    unmanaged_modules.sort();
    unmanaged_modules.dedup();

    // Roles (ADR-0005). Every user-defined role is read; the managed-set cut
    // happens later, by the ids file. What the model cannot hold — a DENY, a
    // column-level grant, a permission outside the closed set, a grant with
    // GRANT OPTION — is reported, never dropped: each is a difference the
    // next plan would otherwise revoke or fail to see.
    for r in &raw.roles {
        schema
            .roles
            .insert(r.name.clone(), pbps_model::Role::default());
    }
    for p in &raw.permissions {
        let Some(role) = schema.roles.get_mut(&p.role) else {
            continue;
        };
        let target = match (&p.securable, p.class) {
            (Securable::Object { schema, name }, _) => {
                pbps_model::GrantTarget::Object(ObjectName::new(schema.clone(), name.clone()))
            }
            (Securable::Schema(schema), _) => pbps_model::GrantTarget::Schema(schema.clone()),
            // The grant is there and readable; only its securable is not. It
            // cannot be named, so it cannot be compared, so it is reported —
            // dropped, it made `pull` write a role narrower than the database
            // holds and the next `plan` revoke what nobody removed.
            (Securable::Unreadable, _) => {
                unexpressible.push(Unexpressible {
                    role: p.role.clone(),
                    target: None,
                    what: format!(
                        "role {}: {} is on {} this connection cannot name (the catalog \
                         returned no name for it, which is what a securable the account \
                         holds nothing on looks like); the declarations cannot express it",
                        p.role.shown(),
                        p.permission,
                        if p.class == 3 {
                            "a schema"
                        } else {
                            "an object"
                        }
                    ),
                });
                continue;
            }
            // The database itself (`CONTROL`, `CREATE TABLE`), a type, an
            // assembly, another principal: nothing a declaration can name,
            // and a role that gained one out of band has changed even when
            // every grant the model does hold still matches (DECISIONS 105).
            (Securable::Unnamed, 0) => {
                unexpressible.push(Unexpressible {
                    role: p.role.clone(),
                    target: None,
                    what: format!(
                        "role {}: {} on the database is not modelled; the declarations cannot \
                         express it",
                        p.role.shown(),
                        p.permission
                    ),
                });
                continue;
            }
            _ => {
                unexpressible.push(Unexpressible {
                    role: p.role.clone(),
                    target: None,
                    what: format!(
                        "role {}: {} on a {} (class {}) is not modelled; the declarations \
                         cannot express it",
                        p.role.shown(),
                        p.permission,
                        p.class_desc.to_ascii_lowercase().replace('_', " "),
                        p.class
                    ),
                });
                continue;
            }
        };
        // The target crosses a snapshot as its string form, in which `(`
        // opens a routine signature; a legal quoted object name may contain
        // one, and `dbo.sales(archive)` would be read back as a grant on a
        // routine (DECISIONS 205). The structured target is kept: only its
        // *string* form is ambiguous, and the target is what scopes the report
        // to the managed set — without it, a grant on an unmanaged object of
        // such a name would be reported, and refused, where an ordinary grant
        // on the same object is ignored (`unexpressible_permissions`).
        if target
            .raw()
            .to_string()
            .parse::<pbps_model::GrantTarget>()
            .as_ref()
            != Ok(&target)
        {
            unexpressible.push(Unexpressible {
                role: p.role.clone(),
                target: Some(target.clone()),
                what: format!(
                    "role {}: {} on [{}].[{}] is on an object whose name contains a period or a \
                     parenthesis, which a declaration cannot spell; the declarations cannot \
                     express it",
                    p.role.shown(),
                    p.permission,
                    match &p.securable {
                        Securable::Object { schema, .. } | Securable::Schema(schema) => schema,
                        // Neither reaches here: both are reported above,
                        // before a target exists to be spelled.
                        Securable::Unreadable | Securable::Unnamed => "",
                    },
                    match &p.securable {
                        Securable::Object { name, .. } => name,
                        // A schema target has no object half, and the other
                        // two are reported above.
                        Securable::Schema(_) | Securable::Unreadable | Securable::Unnamed => "",
                    }
                ),
            });
            continue;
        }
        // Every permission the model cannot hold is left out of the role's
        // set *and* reported as unexpressible, never as a warning alone: a
        // managed role that gained a column-level grant, a DENY, a CONTROL
        // or a grant on a sequence out of band is wider or narrower than
        // the recorded one, and a comparison of the sets that remain would
        // call it clean (DECISIONS 95, 97). Written into the role, a grant
        // on an object the model does not hold would also make `validate`
        // refuse the project `pull` just wrote.
        if let pbps_model::GrantTarget::Object(object) = &target
            && !schema.tables.contains_key(object)
            && !schema
                .modules
                .keys()
                .any(|id| id.referenced_name().as_ref() == Some(object))
        {
            unexpressible.push(Unexpressible {
                role: p.role.clone(),
                target: Some(target.clone()),
                what: format!(
                    "role {}: {} on {target} is on an object pbps does not model, or could not \
                     read; the declarations cannot express it",
                    p.role.shown(),
                    p.permission,
                    target = target.shown(),
                ),
            });
            continue;
        }
        if p.minor_id != 0 {
            unexpressible.push(Unexpressible {
                role: p.role.clone(),
                target: Some(target.clone()),
                what: format!(
                    "role {}: a column-level {} on {target} is not modelled; the declarations \
                     cannot express it",
                    p.role.shown(),
                    p.permission,
                    target = target.shown(),
                ),
            });
            continue;
        }
        match p.state.trim() {
            "G" | "W" => {}
            "D" => {
                unexpressible.push(Unexpressible {
                    role: p.role.clone(),
                    target: Some(target.clone()),
                    what: format!(
                        "role {}: DENY {} on {target} is not modelled (ADR-0005); the \
                         declarations cannot express it",
                        p.role.shown(),
                        p.permission,
                        target = target.shown(),
                    ),
                });
                continue;
            }
            other => {
                unexpressible.push(Unexpressible {
                    role: p.role.clone(),
                    target: Some(target.clone()),
                    what: format!(
                        "role {}: permission state `{other}` on {target} is not modelled; the \
                         declarations cannot express it",
                        p.role.shown(),
                        target = target.shown(),
                    ),
                });
                continue;
            }
        }
        // The model's set is the union of the engines' (ADR-0010 §6), so a
        // word that parses is not yet a word this engine has: the second
        // filter keeps a spelling SQL Server never returns (measured, none of
        // the five is a built-in permission in any class) from being written
        // into a role on the day the catalog grows one, where `validate`
        // would refuse the project `pull` just wrote.
        let permission = match p.permission.parse::<pbps_model::Permission>() {
            Ok(permission) if crate::validate::has_permission(permission) => permission,
            _ => {
                unexpressible.push(Unexpressible {
                    role: p.role.clone(),
                    target: Some(target.clone()),
                    what: format!(
                        "role {}: {} on {target} is outside the permissions pbps manages on SQL \
                         Server; the declarations cannot express it",
                        p.role.shown(),
                        p.permission,
                        target = target.shown(),
                    ),
                });
                continue;
            }
        };
        if p.state.trim() == "W" {
            // Not folded into the plain grant: it is wider, and a comparison
            // that read it as equal would call a widened role clean.
            unexpressible.push(Unexpressible {
                role: p.role.clone(),
                target: Some(target.clone()),
                what: format!(
                    "role {}: {} on {target} is granted WITH GRANT OPTION, which the \
                     declarations cannot express; revoke the grant option by hand \
                     (`REVOKE GRANT OPTION FOR {} ON {} FROM {}`) to bring it under pbps",
                    p.role.shown(),
                    permission.as_str(),
                    p.permission,
                    target.shown(),
                    p.role.shown(),
                    target = target.shown(),
                ),
            });
            continue;
        }
        role.grants.entry(target).or_default().insert(permission);
    }

    Pulled {
        baseline_evidence: None,
        database_collation: Some(raw.database_collation.clone()),
        schema,
        onboarding_notices,
        // The census's sentences follow the others, which keep their order.
        catalog_notices: filegroup_notices
            .into_values()
            .chain(crate::census::notices(&raw.census, raw.census_view_hidden))
            .collect(),
        extension_notices: BTreeMap::new(),
        provided_types: BTreeMap::new(),
        provided_classes: BTreeMap::new(),
        warnings,
        unexpressible,
        limitations,
        unmanaged_modules,
        // This engine grants no principal `EXECUTE` on a procedure it
        // creates, and its `public` is an ordinary database role whose grants
        // are compared like any other role's. There is no engine default here
        // for a declaration to opt back in to.
        public_execute: Default::default(),
        // This reader carries no owner. On this engine a schema has one and a
        // table inherits it, and `sys.database_permissions` records the
        // grantor rather than the owner — so the question #261 asks of
        // PostgreSQL has a different answer here and no caller asks it yet.
        owners: Default::default(),
        // This reader carries no object owner and no session role; both
        // belong to the PostgreSQL grantor rules (ADR-0010 §1).
        session_role: Default::default(),
        // The same rules: this engine's `REVOKE` takes an `AS` clause and its
        // catalog records the grantor, so "no statement from this connection
        // could remove it" is a question with a different shape here, and no
        // caller asks it yet (#251).
        unrevocable: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw_table(id: i32, schema: &str, name: &str) -> RawTable {
        RawTable {
            object_id: id,
            schema: schema.into(),
            name: name.into(),
            temporal_type: 0,
            has_period: false,
            ledger_type: 0,
            is_dropped_ledger_table: false,
            ledger_view_id: None,
            history_table_id: None,
            retention: None,
            period: None,
            compression: None,
            base: RawBase::heap(),
        }
    }

    #[test]
    fn limitation_prose_shows_the_table_once_beside_an_escaped_type_error() {
        for (part, shown) in [
            (
                "a\nb\r\u{1b}[31m\\c\u{200b}",
                r"a\nb\r\u{1b}[31m\\c\u{200b}",
            ),
            ("名前_ünï", "名前_ünï"),
        ] {
            let raw = RawCatalog {
                tables: vec![raw_table(1, "app", part)],
                columns: vec![raw_column(1, "id", "bad\\type\u{200b}")],
                ..Default::default()
            };
            let pulled = assemble(&raw);
            let name = TableName::new("app", part);
            let expected = format!(
                "app.{shown}.id: mssql has no type `bad\\\\type\\u{{200b}}`; it was left out of the declarations"
            );
            assert_eq!(pulled.limitations[0].detail, expected);
            assert_eq!(pulled.warnings[0], expected);
            assert_eq!(pulled.limitations[0].target.object_name(), name);
            assert_eq!(serde_json::to_value(name).unwrap(), format!("app.{part}"));
        }
    }

    /// A versioned pair as the engine builds one (#1176, measured on 17.0):
    /// `dbo.t` with its period `vf`/`vt`, and `hist.t_history` mirroring its
    /// columns under one clustered index `ix_t_history` on `(vt, vf)`, PAGE.
    fn versioned_pair() -> RawCatalog {
        let mut current = raw_table(1, "dbo", "t");
        current.temporal_type = 2;
        current.has_period = true;
        current.history_table_id = Some(2);
        current.retention = Some((6, 5));
        current.period = Some(("vf".into(), "vt".into()));
        current.compression = Some((0, 0));
        let mut history = raw_table(2, "hist", "t_history");
        history.temporal_type = 1;
        history.compression = Some((2, 2));
        let mut columns = Vec::new();
        for id in [1, 2] {
            let mut key = raw_column(id, "id", "int");
            key.is_nullable = false;
            columns.push(key);
            for (name, edge) in [("vf", 1), ("vt", 2)] {
                let mut c = raw_column(id, name, "datetime2");
                c.is_nullable = false;
                c.precision = 27;
                c.scale = 7;
                if id == 1 {
                    c.generated_always_type = edge;
                }
                columns.push(c);
            }
        }
        let key = |column: &str| RawIndexColumn {
            is_disabled: false,
            ignore_dup_key: false,
            object_id: 2,
            index_name: "ix_t_history".into(),
            is_unique: false,
            kind: IndexKind::Clustered,
            filter: None,
            column: column.into(),
            is_included: false,
            is_descending: false,
            placement: Placement::Filegroup,
            filegroup: None,
        };
        RawCatalog {
            tables: vec![current, history],
            columns,
            index_columns: vec![key("vt"), key("vf")],
            ..Default::default()
        }
    }

    /// The pair reads as one table: its period, its history by name, its
    /// retention, and no table for the history (#1176).
    #[test]
    fn a_versioned_pair_reads_as_one_table() {
        let pulled = assemble(&versioned_pair());
        assert!(pulled.limitations.is_empty(), "{:?}", pulled.limitations);
        assert_eq!(
            pulled
                .schema
                .tables
                .keys()
                .map(|name| name.raw().to_string())
                .collect::<Vec<_>>(),
            ["dbo.t"]
        );
        let t = &pulled.schema.tables[&TableName::new("dbo", "t")];
        assert_eq!(
            t.system_time,
            Some(pbps_model::SystemTime {
                start: "vf".into(),
                end: "vt".into(),
                hidden: false,
                versioning: Some(pbps_model::SystemVersioning {
                    history: TableName::new("hist", "t_history"),
                    retention: Some("6 months".parse().unwrap()),
                }),
            })
        );
        assert_eq!(
            t.columns.keys().cloned().collect::<Vec<_>>(),
            [
                pbps_model::ColumnName::from("id"),
                pbps_model::ColumnName::from("vf"),
                pbps_model::ColumnName::from("vt")
            ],
            "the period's columns are the table's"
        );
        assert!(
            pulled.onboarding_notices.is_empty(),
            "{:?}",
            pulled.onboarding_notices
        );

        // INFINITE, hidden, NONE (Express), and a name the engine chose,
        // which is written out with a notice.
        let mut raw = versioned_pair();
        raw.tables[0].retention = Some((-1, -1));
        raw.tables[1].compression = Some((0, 0));
        raw.tables[1].name = "MSSQL_TemporalHistoryFor_1".into();
        for i in &mut raw.index_columns {
            i.index_name = "ix_MSSQL_TemporalHistoryFor_1".into();
        }
        for c in raw
            .columns
            .iter_mut()
            .filter(|c| c.object_id == 1 && c.name != "id")
        {
            c.is_hidden = true;
        }
        let pulled = assemble(&raw);
        assert!(pulled.limitations.is_empty(), "{:?}", pulled.limitations);
        let st = pulled.schema.tables[&TableName::new("dbo", "t")]
            .system_time
            .clone()
            .unwrap();
        assert!(st.hidden);
        let v = st.versioning.unwrap();
        assert_eq!(v.retention, None);
        assert_eq!(
            v.history,
            TableName::new("hist", "MSSQL_TemporalHistoryFor_1")
        );
        assert!(
            pulled.onboarding_notices.len() == 1
                && pulled.onboarding_notices[0].contains("explicitly"),
            "{:?}",
            pulled.onboarding_notices
        );

        // A period alone, with versioning off, is the table with no history.
        let mut raw = versioned_pair();
        raw.tables[0].temporal_type = 0;
        raw.tables[0].history_table_id = None;
        raw.tables.truncate(1);
        let pulled = assemble(&raw);
        assert!(pulled.limitations.is_empty(), "{:?}", pulled.limitations);
        let st = pulled.schema.tables[&TableName::new("dbo", "t")]
            .system_time
            .clone()
            .unwrap();
        assert_eq!(st.versioning, None);
    }

    /// Anything the reader cannot hold leaves the pair out, both tables
    /// named, and never reads as the default (#1176): a history layout other
    /// than the engine's own, field by field, an unreadable history or
    /// retention, and engine-written or hidden columns outside the period.
    #[test]
    fn what_a_pair_cannot_hold_leaves_it_out() {
        type Change = fn(&mut RawCatalog);
        let cases: [(&str, Change, &str); 16] = [
            (
                "an extra index",
                |r| {
                    let mut extra = r.index_columns[0].clone();
                    extra.index_name = "ix_extra".into();
                    extra.kind = IndexKind::Nonclustered;
                    r.index_columns.push(extra);
                },
                "has an index other than `ix_t_history`",
            ),
            (
                "its index renamed",
                |r| {
                    for i in &mut r.index_columns {
                        i.index_name = "cx_t_history".into();
                    }
                },
                "has an index other than `ix_t_history`",
            ),
            (
                "a heap",
                |r| r.index_columns.clear(),
                "has no clustered index",
            ),
            (
                "keys swapped",
                |r| r.index_columns.reverse(),
                "has no clustered index",
            ),
            (
                "a descending key",
                |r| r.index_columns[0].is_descending = true,
                "has no clustered index",
            ),
            (
                "a unique index",
                |r| {
                    for i in &mut r.index_columns {
                        i.is_unique = true;
                    }
                },
                "with options of its own",
            ),
            (
                "a partitioned history",
                |r| {
                    for i in &mut r.index_columns {
                        i.placement = Placement::PartitionScheme;
                    }
                },
                "with options of its own",
            ),
            (
                "ROW compression",
                |r| r.tables[1].compression = Some((1, 1)),
                "compressed otherwise",
            ),
            (
                "mixed compression",
                |r| r.tables[1].compression = Some((0, 2)),
                "compressed otherwise",
            ),
            (
                "a history default",
                |r| {
                    r.columns
                        .iter_mut()
                        .find(|c| c.object_id == 2 && c.name == "id")
                        .unwrap()
                        .default = Some("((0))".into());
                },
                "has a default",
            ),
            (
                "a history column of another type",
                |r| {
                    r.columns
                        .iter_mut()
                        .find(|c| c.object_id == 2 && c.name == "id")
                        .unwrap()
                        .type_name = "bigint".into();
                },
                "does not mirror",
            ),
            (
                "an unreadable history",
                |r| {
                    r.tables.truncate(1);
                },
                "history table cannot be read",
            ),
            (
                "an unknown retention unit",
                |r| r.tables[0].retention = Some((6, 9)),
                "retention unit",
            ),
            (
                "an unreadable retention",
                |r| r.tables[0].retention = None,
                "retention cannot be read",
            ),
            (
                "one hidden period column",
                |r| {
                    r.columns
                        .iter_mut()
                        .find(|c| c.object_id == 1 && c.name == "vf")
                        .unwrap()
                        .is_hidden = true;
                },
                "one of its period's columns is HIDDEN",
            ),
            (
                "a hidden non-period column",
                |r| {
                    r.columns
                        .iter_mut()
                        .find(|c| c.object_id == 1 && c.name == "id")
                        .unwrap()
                        .is_hidden = true;
                },
                "column `id` is HIDDEN",
            ),
        ];
        for (what, change, says) in cases {
            let mut raw = versioned_pair();
            change(&mut raw);
            let pulled = assemble(&raw);
            assert!(
                pulled.schema.tables.is_empty(),
                "{what}: {:?}",
                pulled.schema.tables.keys()
            );
            assert!(
                pulled.limitations.iter().any(|l| {
                    l.target.object_name() == TableName::new("dbo", "t") && l.detail.contains(says)
                }),
                "{what}: {:?}",
                pulled.limitations
            );
            if raw.tables.len() == 2 {
                assert!(
                    pulled.limitations.iter().any(|l| {
                        l.target.object_name() == TableName::new("hist", "t_history")
                            && l.detail.contains("the history table of dbo.t")
                    }),
                    "{what}: {:?}",
                    pulled.limitations
                );
            }
        }
        // And on a table with no period: a column the engine writes.
        let mut raw = RawCatalog::default();
        raw.tables.push(raw_table(5, "dbo", "plain"));
        let mut c = raw_column(5, "tx", "bigint");
        c.generated_always_type = 5;
        raw.columns.push(c);
        let pulled = assemble(&raw);
        assert!(pulled.schema.tables.is_empty());
        assert!(
            pulled.limitations[0]
                .detail
                .contains("outside a PERIOD FOR SYSTEM_TIME"),
            "{:?}",
            pulled.limitations
        );
    }

    /// A versioned pair whose period cannot be read stays out together: the
    /// table, and its history named as its history (#1176).
    #[test]
    fn system_versioning_and_history_are_reported_instead_of_managed() {
        let mut raw = RawCatalog::default();
        for (id, name, temporal_type) in [(1, "current", 2), (2, "history", 1), (3, "plain", 0)] {
            let mut table = raw_table(id, "dbo", name);
            table.temporal_type = temporal_type;
            if temporal_type == 2 {
                table.history_table_id = Some(2);
            }
            raw.tables.push(table);
            raw.columns.push(raw_column(id, "id", "int"));
        }
        let pulled = assemble(&raw);
        assert_eq!(pulled.schema.tables.len(), 1);
        assert!(
            pulled.schema.tables[&TableName::new("dbo", "plain")]
                .columns
                .contains_key("id")
        );
        assert_eq!(pulled.limitations.len(), 2);
        for (name, says) in [
            ("current", "PERIOD FOR SYSTEM_TIME columns cannot be read"),
            ("history", "the history table of dbo.current"),
        ] {
            assert!(pulled.limitations.iter().any(|l| {
                l.target.object_name() == TableName::new("dbo", name) && l.detail.contains(says)
            }));
            assert!(
                pulled
                    .warnings
                    .iter()
                    .any(|w| w.contains(name) && w.contains(says))
            );
        }
    }

    #[test]
    fn a_period_definition_without_active_versioning_is_reported_instead_of_managed() {
        let mut raw = RawCatalog::default();
        let mut table = raw_table(1, "dbo", "disabled");
        table.has_period = true;
        raw.tables.push(table);
        raw.columns.push(raw_column(1, "id", "int"));

        let pulled = assemble(&raw);

        assert!(pulled.schema.tables.is_empty());
        assert_eq!(pulled.limitations.len(), 1);
        assert!(
            pulled.limitations[0]
                .detail
                .contains("PERIOD FOR SYSTEM_TIME")
        );
    }

    fn raw_column(id: i32, name: &str, type_name: &str) -> RawColumn {
        RawColumn {
            object_id: id,
            name: name.into(),
            type_name: type_name.into(),
            max_length: 8,
            precision: 0,
            scale: 0,
            is_nullable: true,
            is_computed: false,
            is_user_defined_type: false,
            identity: None,
            default: None,
            default_constraint: None,
            collation: None,
            computed_definition: None,
            computed_persisted: false,
            generated_always_type: 0,
            is_hidden: false,
        }
    }

    #[test]
    fn nvarchar_lengths_are_bytes_and_come_back_as_characters() {
        let mut c = raw_column(1, "x", "nvarchar");
        c.max_length = 200;
        assert_eq!(column_type(&c).unwrap().raw().to_string(), "nvarchar(100)");
        c.max_length = -1;
        assert_eq!(column_type(&c).unwrap().raw().to_string(), "nvarchar(max)");
        let mut v = raw_column(1, "x", "varchar");
        v.max_length = 200;
        assert_eq!(column_type(&v).unwrap().raw().to_string(), "varchar(200)");
    }

    #[test]
    fn decimal_and_time_types_carry_their_stored_arguments() {
        let mut c = raw_column(1, "x", "numeric");
        (c.precision, c.scale) = (12, 4);
        // numeric normalizes to decimal, same as on the declared side.
        assert_eq!(column_type(&c).unwrap().raw().to_string(), "decimal(12, 4)");
        let mut t = raw_column(1, "x", "datetime2");
        t.scale = 3;
        assert_eq!(column_type(&t).unwrap().raw().to_string(), "datetime2(3)");
    }

    #[test]
    fn stored_parens_are_peeled_only_when_they_wrap_the_whole_string() {
        assert_eq!(strip_stored_parens("((0))"), "0");
        assert_eq!(strip_stored_parens("(getdate())"), "getdate()");
        assert_eq!(strip_stored_parens("([amount]>(0))"), "[amount]>(0)");
        // Peeling this one would change its meaning.
        assert_eq!(strip_stored_parens("(a) AND (b)"), "(a) AND (b)");
        assert_eq!(strip_stored_parens("plain"), "plain");
    }

    /// A column `COLLATE`d away from the database's default is declared with
    /// that collation (#1175); #94 reported it as a limitation when the model
    /// had nowhere to hold it. A column under the default declares none.
    #[test]
    fn a_column_collation_that_differs_from_the_database_default_is_declared() {
        let mut column = raw_column(10, "code", "varchar");
        column.collation = Some("Latin1_General_BIN2".into());
        let mut plain = raw_column(10, "note", "varchar");
        plain.collation = Some("Latin1_General_CI_AS".into());
        let raw = RawCatalog {
            tables: vec![raw_table(10, "dbo", "customer")],
            columns: vec![column, plain],
            database_collation: "Latin1_General_CI_AS".into(),
            ..Default::default()
        };

        let pulled = assemble(&raw);

        let table = &pulled.schema.tables[&TableName::new("dbo", "customer")];
        assert_eq!(
            table.columns["code"].collation,
            Some(pbps_model::Collation::new("Latin1_General_BIN2"))
        );
        // Negative: the default is not spelled, so the column follows the
        // default of the database it is created in.
        assert_eq!(table.columns["note"].collation, None);
        assert!(pulled.limitations.is_empty(), "{:?}", pulled.limitations);
        assert!(pulled.warnings.is_empty(), "{:?}", pulled.warnings);
        assert!(
            pulled.onboarding_notices[0]
                .contains("source database default collation `Latin1_General_CI_AS`")
        );
    }

    /// Matching columns need one database-level notice, not one limitation per
    /// column: the declarations cannot carry the source's default to a target.
    #[test]
    fn matching_character_columns_report_the_source_default_once() {
        let mut inherited = raw_column(10, "code", "varchar");
        inherited.collation = Some("Latin1_General_CI_AS".into());
        let mut explicit = raw_column(10, "code2", "varchar");
        explicit.collation = Some("Latin1_General_CI_AS".into());
        // A non-character column carries no collation at all; it must not be
        // compared against the baseline either.
        let numeric = raw_column(10, "amount", "int");
        let raw = RawCatalog {
            tables: vec![raw_table(10, "dbo", "customer")],
            columns: vec![inherited, explicit, numeric],
            database_collation: "Latin1_General_CI_AS".into(),
            ..Default::default()
        };

        let pulled = assemble(&raw);

        assert!(pulled.limitations.is_empty(), "{:?}", pulled.limitations);
        assert!(pulled.warnings.is_empty(), "{:?}", pulled.warnings);
        assert_eq!(pulled.onboarding_notices.len(), 1);
        assert!(
            pulled.onboarding_notices[0]
                .contains("source database default collation `Latin1_General_CI_AS`")
        );
        assert!(pulled.onboarding_notices[0].contains("target"));
        assert_eq!(
            pulled.schema.tables[&TableName::new("dbo", "customer")]
                .columns
                .len(),
            3
        );
    }

    #[test]
    fn catalogs_without_character_columns_do_not_report_a_database_collation() {
        for columns in [vec![], vec![raw_column(10, "amount", "int")]] {
            let raw = RawCatalog {
                tables: if columns.is_empty() {
                    vec![]
                } else {
                    vec![raw_table(10, "dbo", "customer")]
                },
                columns,
                database_collation: "Latin1_General_CI_AS".into(),
                ..Default::default()
            };
            let pulled = assemble(&raw);
            assert!(pulled.limitations.is_empty(), "{:?}", pulled.limitations);
            assert!(pulled.warnings.is_empty(), "{:?}", pulled.warnings);
            assert!(pulled.onboarding_notices.is_empty());
        }
    }

    #[test]
    fn character_columns_outside_the_user_table_inventory_do_not_report_a_database_collation() {
        let mut system_column = raw_column(99, "name", "nvarchar");
        system_column.collation = Some("Latin1_General_CI_AS".into());
        let raw = RawCatalog {
            tables: vec![raw_table(10, "dbo", "numeric_only")],
            columns: vec![raw_column(10, "amount", "int"), system_column],
            database_collation: "Latin1_General_CI_AS".into(),
            ..Default::default()
        };
        let pulled = assemble(&raw);
        assert!(pulled.warnings.is_empty(), "{:?}", pulled.warnings);
        assert!(pulled.onboarding_notices.is_empty());
        assert!(pulled.limitations.is_empty(), "{:?}", pulled.limitations);
    }

    #[test]
    fn omitted_temporal_character_tables_do_not_report_a_database_collation() {
        for (temporal_type, has_period, says) in [
            (2, true, "PERIOD FOR SYSTEM_TIME"),
            (1, false, "history table"),
            (0, true, "PERIOD FOR SYSTEM_TIME"),
        ] {
            let mut omitted = raw_table(10, "dbo", "omitted");
            omitted.temporal_type = temporal_type;
            omitted.has_period = has_period;
            let mut code = raw_column(10, "code", "varchar");
            code.collation = Some("Latin1_General_CI_AS".into());
            let raw = RawCatalog {
                tables: vec![omitted, raw_table(20, "dbo", "numeric_only")],
                columns: vec![code, raw_column(20, "amount", "int")],
                database_collation: "Latin1_General_CI_AS".into(),
                ..Default::default()
            };
            let pulled = assemble(&raw);
            assert!(pulled.onboarding_notices.is_empty());
            assert_eq!(pulled.schema.tables.len(), 1);
            assert!(
                pulled
                    .schema
                    .tables
                    .contains_key(&TableName::new("dbo", "numeric_only"))
            );
            assert_eq!(pulled.limitations.len(), 1);
            assert_eq!(
                pulled.limitations[0].target.object_name(),
                TableName::new("dbo", "omitted")
            );
            assert!(pulled.limitations[0].detail.contains(says));
            assert_eq!(pulled.warnings, vec![pulled.limitations[0].detail.clone()]);
        }
    }

    /// A computed column is read into its own section, with its expression
    /// unwrapped as a check's is, its persistence, and NOT NULL wherever a
    /// persisted one is not nullable. One whose definition cannot be read is
    /// a limitation by name, never an ordinary column (#1174).
    #[test]
    fn a_computed_column_is_read_into_its_own_section() {
        let computed = |name: &str, definition: Option<&str>, persisted: bool, nullable: bool| {
            let mut c = raw_column(10, name, "int");
            c.is_computed = true;
            c.computed_definition = definition.map(str::to_owned);
            c.computed_persisted = persisted;
            c.is_nullable = nullable;
            c
        };
        let raw = RawCatalog {
            tables: vec![raw_table(10, "dbo", "t")],
            columns: vec![
                raw_column(10, "a", "int"),
                computed("c1", Some("([a]*(2))"), false, true),
                computed("c2", Some("(isnull([a],(0)))"), true, false),
                computed("c3", Some("([a]+(1))"), true, true),
                computed("hidden", None, false, true),
            ],
            ..Default::default()
        };
        let pulled = assemble(&raw);
        let table = &pulled.schema.tables[&TableName::new("dbo", "t")];
        assert_eq!(
            table.columns.keys().cloned().collect::<Vec<_>>(),
            [pbps_model::ColumnName::from("a")]
        );
        let read = |name: &str| table.computed[name].clone();
        assert_eq!(
            read("c1"),
            pbps_model::ComputedColumn {
                expression: "[a]*(2)".into(),
                persisted: false,
                not_null: false
            }
        );
        assert!(read("c2").persisted && read("c2").not_null);
        assert!(read("c3").persisted && !read("c3").not_null);
        assert!(!table.computed.contains_key("hidden"));
        assert!(pulled.limitations.iter().any(|l| {
            l.detail.contains("t.hidden") && l.detail.contains("definition cannot be read")
        }));
    }

    #[test]
    fn omitted_character_columns_do_not_report_a_database_collation() {
        for computed in [true, false] {
            for keep_numeric_column in [true, false] {
                let mut code =
                    raw_column(10, "code", if computed { "varchar" } else { "code_type" });
                code.collation = Some("Latin1_General_CI_AS".into());
                code.is_computed = computed;
                code.is_user_defined_type = !computed;
                let mut raw = RawCatalog {
                    tables: vec![raw_table(10, "dbo", "customer")],
                    columns: vec![code],
                    database_collation: "Latin1_General_CI_AS".into(),
                    ..Default::default()
                };
                if keep_numeric_column {
                    raw.columns.push(raw_column(10, "amount", "int"));
                }
                let pulled = assemble(&raw);
                assert!(pulled.onboarding_notices.is_empty());
                let table_name = TableName::new("dbo", "customer");
                if keep_numeric_column {
                    let table = &pulled.schema.tables[&table_name];
                    assert_eq!(table.columns.len(), 1);
                    assert!(table.columns.contains_key("amount"));
                } else {
                    assert!(pulled.schema.tables.is_empty());
                    assert!(pulled.limitations.iter().any(|limitation| {
                        limitation.detail.contains("no supported columns remain")
                    }));
                }
                assert!(pulled.limitations.iter().any(|limitation| {
                    limitation.target.object_name() == table_name
                        && limitation.detail.contains("customer.code")
                        && limitation.detail.contains(if computed {
                            "computed column"
                        } else {
                            "user-defined type"
                        })
                }));
                assert_eq!(pulled.warnings.len(), pulled.limitations.len());
            }
        }
    }

    fn one_table_catalog() -> RawCatalog {
        let mut id_col = raw_column(10, "id", "bigint");
        id_col.is_nullable = false;
        id_col.identity = Some((1, 1));
        let mut email = raw_column(10, "email", "nvarchar");
        email.max_length = 510;
        let mut status = raw_column(10, "status", "tinyint");
        status.is_nullable = false;
        status.default = Some("((0))".into());
        RawCatalog {
            tables: vec![raw_table(10, "dbo", "customer")],
            columns: vec![id_col, email, status],
            key_columns: vec![RawKeyColumn {
                is_disabled: false,
                ignore_dup_key: false,
                index_type: 1,
                object_id: 10,
                constraint_name: "pk_customer".into(),
                is_primary: true,
                column: "id".into(),
                placement: Placement::Filegroup,
                filegroup: None,
            }],
            ..Default::default()
        }
    }

    /// A grant on something the model does not hold — a sequence, a synonym,
    /// a module that could not be read — is reported and left out. Written
    /// into the role, `validate` would refuse the project `pull` just wrote.
    #[test]
    fn a_grant_on_an_unmodelled_object_is_reported_and_left_out() {
        let mut raw = one_table_catalog();
        raw.roles.push(RawRole {
            name: "app_reader".into(),
        });
        let grant = |object: Option<&str>, class: u8| RawPermission {
            role: "app_reader".into(),
            class,
            class_desc: if class == 1 {
                "OBJECT_OR_COLUMN"
            } else {
                "SCHEMA"
            }
            .into(),
            permission: "SELECT".into(),
            state: "G".into(),
            securable: match object {
                Some(name) => Securable::Object {
                    schema: "dbo".into(),
                    name: name.to_owned(),
                },
                None => Securable::Schema("dbo".into()),
            },
            minor_id: 0,
        };
        raw.permissions.push(grant(Some("customer"), 1));
        raw.permissions.push(grant(Some("order_seq"), 1));
        raw.permissions.push(grant(None, 3));
        let p = assemble(&raw);
        let role = &p.schema.roles["app_reader"];
        let targets: Vec<String> = role
            .grants
            .keys()
            .map(|name| name.raw().to_string())
            .collect();
        assert_eq!(targets, ["dbo.customer", "schema::dbo"]);
        assert!(p.warnings.is_empty(), "{:?}", p.warnings);
        assert_eq!(p.unexpressible.len(), 1, "{:?}", p.unexpressible);
        assert_eq!(p.unexpressible[0].role, "app_reader".into());
        assert!(
            p.unexpressible[0].what.contains("dbo.order_seq")
                && p.unexpressible[0].what.contains("does not model"),
            "{:?}",
            p.unexpressible
        );
    }

    /// A word the model spells for the other engine (ADR-0010 §6) is not a
    /// word this engine's catalog returns — measured, none of the five is a
    /// built-in permission in any class — and if it ever did, it is reported
    /// and left out like `CONTROL`, never written into a role `validate`
    /// would then refuse.
    #[test]
    fn a_catalog_word_the_model_holds_for_the_other_engine_is_reported_and_left_out() {
        let mut raw = one_table_catalog();
        raw.roles.push(RawRole {
            name: "app_reader".into(),
        });
        let grant = |permission: &str| RawPermission {
            role: "app_reader".into(),
            class: 1,
            class_desc: "OBJECT_OR_COLUMN".into(),
            permission: permission.into(),
            state: "G".into(),
            securable: Securable::Object {
                schema: "dbo".into(),
                name: "customer".into(),
            },
            minor_id: 0,
        };
        raw.permissions.push(grant("SELECT"));
        raw.permissions.push(grant("TRUNCATE"));
        let p = assemble(&raw);
        let held = &p.schema.roles["app_reader"].grants[&"dbo.customer".parse().unwrap()];
        assert_eq!(
            held.iter().copied().collect::<Vec<_>>(),
            [pbps_model::Permission::Select]
        );
        assert_eq!(p.unexpressible.len(), 1, "{:?}", p.unexpressible);
        assert!(
            p.unexpressible[0].what.contains("TRUNCATE")
                && p.unexpressible[0].what.contains("on SQL Server"),
            "{:?}",
            p.unexpressible
        );
    }

    /// A grant target's string form gives `(` a meaning, and a legal quoted
    /// object name may contain one: read back, `dbo.sales(archive)` would be
    /// a grant on a routine, not on the table it was granted on (DECISIONS
    /// 205). Reported, and left out of the set — with the structured target
    /// kept, so the report is still scoped to the managed set.
    #[test]
    fn a_grant_on_an_object_whose_name_cannot_be_spelled_is_unexpressible() {
        let mut raw = one_table_catalog();
        raw.roles.push(RawRole {
            name: "app_reader".into(),
        });
        let grant = |object: &str| RawPermission {
            role: "app_reader".into(),
            class: 1,
            class_desc: "OBJECT_OR_COLUMN".into(),
            permission: "SELECT".into(),
            state: "G".into(),
            securable: Securable::Object {
                schema: "dbo".into(),
                name: object.to_owned(),
            },
            minor_id: 0,
        };
        raw.permissions.push(grant("customer"));
        raw.permissions.push(grant("sales(archive)"));
        raw.permissions.push(grant("audit.v1"));
        let p = assemble(&raw);
        let targets: Vec<String> = p.schema.roles["app_reader"]
            .grants
            .keys()
            .map(|name| name.raw().to_string())
            .collect();
        assert_eq!(targets, ["dbo.customer"], "{:?}", p.unexpressible);
        assert_eq!(p.unexpressible.len(), 2, "{:?}", p.unexpressible);
        for u in &p.unexpressible {
            assert_eq!(u.role, "app_reader".into());
            assert!(u.what.contains("period or a parenthesis"), "{u:?}");
        }
        let targets: Vec<Option<pbps_model::GrantTarget>> =
            p.unexpressible.iter().map(|u| u.target.clone()).collect();
        assert_eq!(
            targets,
            [
                Some(pbps_model::GrantTarget::Object(ObjectName::new(
                    "dbo",
                    "sales(archive)"
                ))),
                Some(pbps_model::GrantTarget::Object(ObjectName::new(
                    "dbo", "audit.v1"
                ))),
            ],
            "the securable stays structured, so the managed-set scope still applies"
        );
        assert!(
            p.unexpressible[0].what.contains("[dbo].[sales(archive)]")
                || p.unexpressible[1].what.contains("[dbo].[sales(archive)]"),
            "{:?}",
            p.unexpressible
        );
    }

    /// Wider than the plain grant, so never the plain grant: left out of the
    /// set and reported where a drift check will see it, not in a warning.
    #[test]
    fn a_grant_with_grant_option_is_unexpressible_not_a_plain_grant() {
        let mut raw = one_table_catalog();
        raw.roles.push(RawRole {
            name: "app_reader".into(),
        });
        let grant = |permission: &str, state: &str| RawPermission {
            role: "app_reader".into(),
            class: 1,
            class_desc: "OBJECT_OR_COLUMN".into(),
            permission: permission.into(),
            state: state.into(),
            securable: Securable::Object {
                schema: "dbo".into(),
                name: "customer".into(),
            },
            minor_id: 0,
        };
        raw.permissions.push(grant("SELECT", "G"));
        raw.permissions.push(grant("UPDATE", "W"));
        raw.permissions.push(grant("DELETE", "D"));
        raw.permissions.push(grant("CONTROL", "G"));
        let mut column = grant("INSERT", "G");
        column.minor_id = 2;
        raw.permissions.push(column);
        let p = assemble(&raw);
        let target: pbps_model::GrantTarget = "dbo.customer".parse().unwrap();
        let grants = &p.schema.roles["app_reader"].grants[&target];
        assert_eq!(
            grants.iter().copied().collect::<Vec<_>>(),
            [pbps_model::Permission::Select],
            "only the plain grant on the whole object is the declaration's"
        );
        let what: Vec<&str> = p.unexpressible.iter().map(|u| u.what.as_str()).collect();
        assert_eq!(what.len(), 4, "{what:?}");
        assert!(
            p.unexpressible
                .iter()
                .all(|u| u.role == "app_reader".into())
        );
        assert!(
            what.iter()
                .any(|w| w.contains("WITH GRANT OPTION")
                    && w.contains("REVOKE GRANT OPTION FOR UPDATE")),
            "{what:?}"
        );
        assert!(what.iter().any(|w| w.contains("DENY DELETE")), "{what:?}");
        assert!(what.iter().any(|w| w.contains("CONTROL")), "{what:?}");
        assert!(
            what.iter().any(|w| w.contains("column-level INSERT")),
            "{what:?}"
        );
        assert!(p.warnings.is_empty(), "{:?}", p.warnings);
    }

    /// The row arrives, the grant is real, and only its securable has no
    /// name: dropped as if it were not there, `pull` wrote a role narrower
    /// than the database holds and the next `plan` proposed a `REVOKE` of a
    /// permission nobody removed (issue #93).
    #[test]
    fn a_grant_whose_securable_cannot_be_named_is_reported_not_dropped() {
        let mut raw = one_table_catalog();
        raw.roles.push(RawRole {
            name: "app_reader".into(),
        });
        let grant = |permission: &str, class: u8, securable: Securable| RawPermission {
            role: "app_reader".into(),
            class,
            class_desc: if class == 1 {
                "OBJECT_OR_COLUMN"
            } else {
                "SCHEMA"
            }
            .into(),
            permission: permission.into(),
            state: "G".into(),
            securable,
            minor_id: 0,
        };
        raw.permissions
            .push(grant("SELECT", 1, Securable::Unreadable));
        raw.permissions
            .push(grant("EXECUTE", 3, Securable::Unreadable));
        // The negative case: a grant whose securable the catalog did name is
        // still the role's, and costs no report.
        raw.permissions.push(grant(
            "SELECT",
            1,
            Securable::Object {
                schema: "dbo".into(),
                name: "customer".into(),
            },
        ));

        let p = assemble(&raw);
        let targets: Vec<String> = p.schema.roles["app_reader"]
            .grants
            .keys()
            .map(|name| name.raw().to_string())
            .collect();
        assert_eq!(targets, ["dbo.customer"]);
        assert_eq!(p.unexpressible.len(), 2, "{:?}", p.unexpressible);
        assert!(
            p.unexpressible
                .iter()
                .all(|u| u.role == "app_reader".into())
        );
        assert!(
            p.unexpressible.iter().all(|u| u.target.is_none()),
            "there is no name to scope the report by: {:?}",
            p.unexpressible
        );
        let what: Vec<&str> = p.unexpressible.iter().map(|u| u.what.as_str()).collect();
        assert!(
            what[0].contains("SELECT is on an object this connection cannot name"),
            "{what:?}"
        );
        assert!(
            what[1].contains("EXECUTE is on a schema this connection cannot name"),
            "{what:?}"
        );
    }

    /// A permission at the database, or on a class the model does not hold,
    /// has no target a declaration can name — and a role that gained one has
    /// changed even when its object grants still match (DECISIONS 105).
    #[test]
    fn a_permission_of_a_class_the_model_does_not_hold_is_unexpressible() {
        let mut raw = one_table_catalog();
        raw.roles.push(RawRole {
            name: "app_reader".into(),
        });
        let grant = |class: u8, class_desc: &str, permission: &str| RawPermission {
            role: "app_reader".into(),
            class,
            class_desc: class_desc.into(),
            permission: permission.into(),
            state: "G".into(),
            securable: Securable::Unnamed,
            minor_id: 0,
        };
        raw.permissions.push(grant(0, "DATABASE", "CREATE TABLE"));
        raw.permissions.push(grant(0, "DATABASE", "CONTROL"));
        raw.permissions
            .push(grant(4, "DATABASE_PRINCIPAL", "IMPERSONATE"));
        let p = assemble(&raw);
        assert!(p.schema.roles["app_reader"].grants.is_empty());
        let what: Vec<&str> = p.unexpressible.iter().map(|u| u.what.as_str()).collect();
        assert_eq!(what.len(), 3, "{what:?}");
        assert!(
            what.iter()
                .any(|w| w.contains("CREATE TABLE on the database")),
            "{what:?}"
        );
        assert!(
            what.iter().any(|w| w.contains("CONTROL on the database")),
            "{what:?}"
        );
        assert!(
            what.iter()
                .any(|w| w.contains("IMPERSONATE on a database principal (class 4)")),
            "{what:?}"
        );
        assert!(p.warnings.is_empty(), "{:?}", p.warnings);
    }

    #[test]
    fn a_full_table_assembles_with_no_warnings() {
        let p = assemble(&one_table_catalog());
        assert_eq!(p.warnings, Vec::<String>::new());
        let t = p
            .schema
            .tables
            .get(&TableName::new("dbo", "customer"))
            .unwrap();
        assert_eq!(
            t.columns["id"].value_source,
            pbps_model::ValueSource::Identity(Identity {
                seed: 1,
                increment: 1,
                options: Default::default(),
            })
        );
        assert_eq!(t.columns["email"].ty.raw().to_string(), "nvarchar(255)");
        assert_eq!(
            t.columns["status"].value_source,
            pbps_model::ValueSource::Default("0".into())
        );
        assert_eq!(
            t.primary_key.as_ref().unwrap().columns,
            vec![pbps_model::ColumnName::from("id").to_owned()]
        );
    }

    /// Losing a column silently is the one unforgivable failure of pull: the
    /// generated declarations would plan its destruction.
    #[test]
    fn unsupported_columns_are_warned_about_never_dropped_silently() {
        let mut raw = one_table_catalog();
        let mut computed = raw_column(10, "total", "money");
        computed.is_computed = true;
        raw.columns.push(computed);
        let mut udt = raw_column(10, "region_code", "my_udt");
        udt.is_user_defined_type = true;
        raw.columns.push(udt);

        let p = assemble(&raw);
        assert_eq!(p.warnings.len(), 2, "{:?}", p.warnings);
        assert_eq!(p.limitations.len(), 2, "{:?}", p.limitations);
        assert!(
            p.limitations
                .iter()
                .all(|limitation| limitation.target.object_name()
                    == TableName::new("dbo", "customer"))
        );
        assert!(p.warnings[0].contains("computed"), "{:?}", p.warnings);
        assert!(p.warnings[1].contains("my_udt"), "{:?}", p.warnings);
        // The table itself survives with the supported columns.
        let t = p
            .schema
            .tables
            .get(&TableName::new("dbo", "customer"))
            .unwrap();
        assert_eq!(t.columns.len(), 3);
    }

    #[test]
    fn a_table_with_no_expressible_columns_is_left_out_entirely() {
        let mut c = raw_column(11, "only", "geometry_udt");
        c.is_user_defined_type = true;
        let raw = RawCatalog {
            tables: vec![raw_table(11, "dbo", "shapes")],
            columns: vec![c],
            ..Default::default()
        };
        let p = assemble(&raw);
        assert!(p.schema.tables.is_empty());
        assert_eq!(
            p.limitations[0].target.object_name(),
            TableName::new("dbo", "shapes")
        );
        assert!(
            p.warnings.iter().any(|w| w.contains("whole table")),
            "{:?}",
            p.warnings
        );
    }

    #[test]
    fn multi_column_keys_keep_their_order() {
        let mut raw = one_table_catalog();
        raw.key_columns = vec![
            RawKeyColumn {
                is_disabled: false,
                ignore_dup_key: false,
                index_type: 1,
                object_id: 10,
                constraint_name: "pk_customer".into(),
                is_primary: true,
                column: "email".into(),
                placement: Placement::Filegroup,
                filegroup: None,
            },
            RawKeyColumn {
                is_disabled: false,
                ignore_dup_key: false,
                index_type: 1,
                object_id: 10,
                constraint_name: "pk_customer".into(),
                is_primary: true,
                column: "id".into(),
                placement: Placement::Filegroup,
                filegroup: None,
            },
        ];
        let p = assemble(&raw);
        let t = &p.schema.tables[&TableName::new("dbo", "customer")];
        assert_eq!(
            t.primary_key.as_ref().unwrap().columns,
            [
                pbps_model::ColumnName::from("email"),
                pbps_model::ColumnName::from("id")
            ]
        );
    }

    #[test]
    fn foreign_keys_line_both_sides_up_in_order() {
        let mut raw = one_table_catalog();
        for (a, b) in [("id", "cid"), ("email", "cemail")] {
            raw.foreign_key_columns.push(RawForeignKeyColumn {
                object_id: 10,
                constraint_name: "fk_x".into(),
                ref_schema: "dbo".into(),
                ref_table: "other".into(),
                ref_object_id: 0,
                ref_key: None,
                column: a.into(),
                ref_column: b.into(),
                on_delete: 1,
                on_update: 0,
                is_disabled: false,
                is_not_trusted: false,
                is_not_for_replication: false,
            });
        }
        let p = assemble(&raw);
        let fk = &p.schema.tables[&TableName::new("dbo", "customer")].foreign_keys["fk_x"];
        assert_eq!(
            fk.columns,
            [
                pbps_model::ColumnName::from("id"),
                pbps_model::ColumnName::from("email")
            ]
        );
        assert_eq!(
            fk.references_columns,
            [
                pbps_model::ColumnName::from("cid"),
                pbps_model::ColumnName::from("cemail")
            ]
        );
        assert_eq!(fk.on_delete, ReferentialAction::Cascade);
        assert_eq!(fk.on_update, ReferentialAction::NoAction);
    }

    #[test]
    fn unmodelled_foreign_key_enforcement_is_reported_once_per_constraint() {
        for (disabled, untrusted, replication) in [
            (false, false, false),
            (true, false, false),
            (false, true, false),
            (false, false, true),
            (true, true, true),
        ] {
            let mut raw = one_table_catalog();
            for (column, referenced) in [("id", "cid"), ("email", "cemail")] {
                raw.foreign_key_columns.push(RawForeignKeyColumn {
                    object_id: 10,
                    constraint_name: "fk_state".into(),
                    ref_schema: "dbo".into(),
                    ref_table: "other".into(),
                    ref_object_id: 0,
                    ref_key: None,
                    column: column.into(),
                    ref_column: referenced.into(),
                    on_delete: 0,
                    on_update: 0,
                    is_disabled: disabled,
                    is_not_trusted: untrusted,
                    is_not_for_replication: replication,
                });
            }
            let pulled = assemble(&raw);
            let name = TableName::new("dbo", "customer");
            let unsupported = disabled || untrusted || replication;
            assert_eq!(
                pulled.schema.tables[&name].foreign_keys.is_empty(),
                unsupported
            );
            let notes: Vec<_> = pulled
                .limitations
                .iter()
                .filter(|l| l.detail.contains("fk_state"))
                .collect();
            assert_eq!(notes.len(), usize::from(unsupported), "{pulled:?}");
            if unsupported {
                assert_eq!(notes[0].target, LimitationTarget::Relation(name));
                for (present, state) in [
                    (disabled, "disabled"),
                    (untrusted, "untrusted"),
                    (replication, "NOT FOR REPLICATION"),
                ] {
                    if present {
                        assert!(notes[0].detail.contains(state));
                    }
                }
            } else {
                assert_eq!(
                    pulled.schema.tables[&name].foreign_keys["fk_state"].columns,
                    [
                        pbps_model::ColumnName::from("id"),
                        pbps_model::ColumnName::from("email")
                    ]
                );
            }
        }
    }

    #[test]
    fn a_foreign_key_to_a_temporal_table_is_reported_instead_of_declared() {
        let mut raw = one_table_catalog();
        let mut temporal = raw_table(11, "dbo", "versioned");
        temporal.temporal_type = 2;
        raw.tables.push(temporal);
        raw.foreign_key_columns.push(RawForeignKeyColumn {
            object_id: 10,
            constraint_name: "fk_customer_versioned".into(),
            ref_schema: "dbo".into(),
            ref_table: "versioned".into(),
            ref_object_id: 0,
            ref_key: None,
            column: "id".into(),
            ref_column: "id".into(),
            on_delete: 0,
            on_update: 0,
            is_disabled: false,
            is_not_trusted: false,
            is_not_for_replication: false,
        });

        let pulled = assemble(&raw);

        assert!(
            pulled.schema.tables[&TableName::new("dbo", "customer")]
                .foreign_keys
                .is_empty()
        );
        assert!(pulled.limitations.iter().any(|limitation| {
            limitation.target.object_name() == TableName::new("dbo", "customer")
                && limitation.detail.contains("fk_customer_versioned")
                && limitation.detail.contains("dbo.versioned")
        }));
    }

    fn key(
        object_id: i32,
        name: &str,
        is_primary: bool,
        index_type: u8,
        column: &str,
    ) -> RawKeyColumn {
        RawKeyColumn {
            is_disabled: false,
            ignore_dup_key: false,
            index_type,
            object_id,
            constraint_name: name.into(),
            is_primary,
            column: column.into(),
            placement: Placement::Filegroup,
            filegroup: None,
        }
    }

    /// #1199: a foreign key bound to a standalone unique index the assembler
    /// leaves out — of a kind the model does not hold, or with
    /// `IGNORE_DUP_KEY` — went on being declared, and bootstrap then had no
    /// candidate key to bind it to. Since #1178 a clustered unique index is
    /// declared, so a foreign key into one stays.
    #[test]
    fn a_foreign_key_into_a_left_out_unique_index_is_left_out_too() {
        let mut raw = RawCatalog::default();
        for (id, name) in [(1, "p"), (2, "q"), (3, "r"), (4, "ch"), (5, "s")] {
            raw.tables.push(raw_table(id, "dbo", name));
            raw.columns.push(raw_column(id, "code", "int"));
        }
        let index = |object_id, name: &str, kind, ignore_dup_key| RawIndexColumn {
            is_disabled: false,
            ignore_dup_key,
            object_id,
            index_name: name.into(),
            is_unique: true,
            kind,
            filter: None,
            column: "code".into(),
            is_included: false,
            is_descending: false,
            placement: Placement::Filegroup,
            filegroup: None,
        };
        raw.index_columns = vec![
            index(1, "ux_p_code", IndexKind::Unmodelled(7), false),
            index(2, "ux_q_code", IndexKind::Nonclustered, true),
            // The controls: unique indexes the declarations hold.
            index(3, "ux_r_code", IndexKind::Nonclustered, false),
            index(5, "ux_s_code", IndexKind::Clustered, false),
        ];
        for (name, ref_object_id, ref_table, ref_key) in [
            ("fk_ch_p", 1, "p", "ux_p_code"),
            ("fk_ch_q", 2, "q", "ux_q_code"),
            ("fk_ch_r", 3, "r", "ux_r_code"),
            ("fk_ch_s", 5, "s", "ux_s_code"),
        ] {
            raw.foreign_key_columns.push(RawForeignKeyColumn {
                object_id: 4,
                constraint_name: name.into(),
                ref_schema: "dbo".into(),
                ref_table: ref_table.into(),
                ref_object_id,
                ref_key: Some(ref_key.into()),
                column: "code".into(),
                ref_column: "code".into(),
                on_delete: 0,
                on_update: 0,
                is_disabled: false,
                is_not_trusted: false,
                is_not_for_replication: false,
            });
        }

        let pulled = assemble(&raw);

        let ch = &pulled.schema.tables[&TableName::new("dbo", "ch")].foreign_keys;
        assert_eq!(
            ch.keys()
                .map(pbps_model::ObjectLocalName::raw)
                .collect::<Vec<_>>(),
            ["fk_ch_r", "fk_ch_s"]
        );
        for (fk, index, table) in [("fk_ch_p", "ux_p_code", "p"), ("fk_ch_q", "ux_q_code", "q")] {
            assert!(
                pulled.limitations.iter().any(|l| {
                    l.target.object_name() == TableName::new("dbo", "ch")
                        && l.detail.contains(&format!(
                            "foreign key `{fk}` references unique index `{index}` of dbo.{table}"
                        ))
                }),
                "{fk}: {:?}",
                pulled.limitations
            );
        }
        // One per left-out index and one per foreign key that went with it.
        assert_eq!(pulled.limitations.len(), 4, "{:?}", pulled.limitations);
    }

    /// #1438: a column the reader leaves out — a computed column whose
    /// definition it cannot see, a column of an alias type — took nothing
    /// with it, so a key, index, check or foreign key over it was declared,
    /// and validation then refused the pulled table ("not a column of this
    /// table"). Each now goes with its column, by name, and the rest of the
    /// table stays.
    #[test]
    fn an_object_over_a_left_out_column_is_left_out_with_it() {
        let mut raw = RawCatalog {
            tables: vec![
                raw_table(10, "dbo", "t"),
                raw_table(20, "dbo", "u"),
                raw_table(30, "dbo", "ch"),
            ],
            ..Default::default()
        };
        let mut hidden = raw_column(10, "hidden", "int");
        hidden.is_computed = true;
        let id = |object_id| {
            let mut c = raw_column(object_id, "id", "int");
            c.is_nullable = false;
            c
        };
        let alias = |object_id, name: &str| {
            let mut c = raw_column(object_id, name, "money_t");
            c.is_user_defined_type = true;
            c
        };
        raw.columns = vec![
            id(10),
            raw_column(10, "a", "int"),
            hidden,
            alias(10, "m"),
            id(20),
            alias(20, "v"),
            id(30),
            raw_column(30, "a", "int"),
            raw_column(30, "m", "int"),
        ];
        raw.key_columns = vec![
            key(10, "pk_t", true, 1, "id"),
            // Only the column left out is named; `a` is an ordinary column.
            key(10, "uq_t_a_m", false, 2, "a"),
            key(10, "uq_t_a_m", false, 2, "m"),
            // The rows of u are clustered on a key over a left-out column, so
            // its nonclustered primary key cannot say how they are laid out.
            key(20, "uq_u_v", false, 1, "v"),
            key(20, "pk_u", true, 2, "id"),
        ];
        let index = |name: &str, column: &str, is_included| RawIndexColumn {
            is_disabled: false,
            ignore_dup_key: false,
            object_id: 10,
            index_name: name.into(),
            is_unique: false,
            kind: IndexKind::Nonclustered,
            filter: None,
            column: column.into(),
            is_included,
            is_descending: false,
            placement: Placement::Filegroup,
            filegroup: None,
        };
        raw.index_columns = vec![
            index("ix_hidden", "hidden", false),
            index("ix_a_with_m", "a", false),
            index("ix_a_with_m", "m", true),
            index("ix_a", "a", false),
        ];
        let check = |constraint_object_id, name: &str| RawCheck {
            is_disabled: false,
            is_not_trusted: false,
            is_not_for_replication: false,
            object_id: 10,
            constraint_object_id,
            name: name.into(),
            definition: "(1=1)".into(),
        };
        raw.checks = vec![check(11, "ck_m"), check(12, "ck_a")];
        raw.check_columns = vec![
            RawCheckColumn {
                constraint_object_id: 11,
                column: "m".into(),
            },
            RawCheckColumn {
                constraint_object_id: 12,
                column: "a".into(),
            },
        ];
        let fk = |object_id, name: &str, ref_object_id, ref_table: &str, ref_key: &str| {
            [("a", "a"), ("m", "m")].map(|(column, ref_column)| RawForeignKeyColumn {
                object_id,
                constraint_name: name.into(),
                ref_schema: "dbo".into(),
                ref_table: ref_table.into(),
                ref_object_id,
                ref_key: Some(ref_key.into()),
                column: column.into(),
                ref_column: ref_column.into(),
                on_delete: 0,
                on_update: 0,
                is_disabled: false,
                is_not_trusted: false,
                is_not_for_replication: false,
            })
        };
        // One over t's own left-out column, and one from ch into the key of t
        // that goes with it.
        raw.foreign_key_columns = [
            fk(10, "fk_t_ch", 30, "ch", "pk_ch"),
            fk(30, "fk_ch_t", 10, "t", "uq_t_a_m"),
        ]
        .concat();

        let pulled = assemble(&raw);

        let table = |name: &str| &pulled.schema.tables[&TableName::new("dbo", name)];
        for name in ["t", "u", "ch"] {
            let errors = crate::validate::table(&TableName::new("dbo", name), table(name));
            assert!(errors.is_empty(), "{name}: {errors:?}");
        }
        let t = table("t");
        assert_eq!(
            t.columns.keys().cloned().collect::<Vec<_>>(),
            [
                pbps_model::ColumnName::from("id"),
                pbps_model::ColumnName::from("a")
            ]
        );
        assert_eq!(
            t.primary_key.as_ref().unwrap().columns,
            [pbps_model::ColumnName::from("id")]
        );
        assert!(t.unique.is_empty(), "{:?}", t.unique);
        assert_eq!(
            t.indexes
                .keys()
                .map(pbps_model::ObjectLocalName::raw)
                .collect::<Vec<_>>(),
            ["ix_a"]
        );
        assert_eq!(
            t.checks
                .keys()
                .map(pbps_model::ObjectLocalName::raw)
                .collect::<Vec<_>>(),
            ["ck_a"]
        );
        assert!(t.foreign_keys.is_empty(), "{:?}", t.foreign_keys);
        let u = table("u");
        assert!(u.primary_key.is_none() && u.unique.is_empty(), "{u:?}");
        assert!(table("ch").foreign_keys.is_empty());

        for (on, detail) in [
            (
                "t",
                "index `ix_hidden` is over column `hidden`, which was left out",
            ),
            (
                "t",
                "index `ix_a_with_m` is over column `m`, which was left out",
            ),
            (
                "t",
                "unique constraint `uq_t_a_m` is over column `m`, which was left out",
            ),
            (
                "t",
                "check constraint `ck_m` is over column `m`, which was left out",
            ),
            (
                "t",
                "foreign key `fk_t_ch` is over column `m`, which was left out",
            ),
            (
                "u",
                "unique constraint `uq_u_v` is over column `v`, which was left out",
            ),
            (
                "u",
                "primary key `pk_u` is nonclustered beside the clustered index `uq_u_v`",
            ),
            (
                "ch",
                "foreign key `fk_ch_t` references key `uq_t_a_m` of dbo.t",
            ),
        ] {
            assert!(
                pulled.limitations.iter().any(|l| {
                    l.target.object_name() == TableName::new("dbo", on) && l.detail.contains(detail)
                }),
                "{detail}: {:?}",
                pulled.limitations
            );
        }
        // Those eight and the three columns themselves; nothing else.
        assert_eq!(pulled.limitations.len(), 11, "{:?}", pulled.limitations);
    }

    /// #2147, #2148: a computed column whose expression reads a left-out
    /// column, and a filtered index whose filter alone reads one, were still
    /// declared, so bootstrapping the pulled table failed at `CREATE TABLE`
    /// or `CREATE INDEX`. Each now goes with the column, and an index over a
    /// computed column left out this way goes with it in turn. The negative
    /// cases: a computed column and a filtered index over a kept column stay.
    #[test]
    fn a_computed_column_or_filter_reading_a_left_out_column_goes_with_it() {
        let mut raw = RawCatalog {
            tables: vec![raw_table(10, "dbo", "t")],
            ..Default::default()
        };
        let mut id = raw_column(10, "id", "int");
        id.is_nullable = false;
        let mut m = raw_column(10, "m", "money_t");
        m.is_user_defined_type = true;
        let computed = |name: &str, definition: &str| {
            let mut c = raw_column(10, name, "int");
            c.is_computed = true;
            c.computed_definition = Some(definition.into());
            c
        };
        raw.columns = vec![
            id,
            raw_column(10, "a", "int"),
            m,
            computed("c", "([m]*(2))"),
            computed("e", "([a]+(1))"),
        ];
        let read = |reader, name: &str, column: &str| RawReadColumn {
            object_id: 10,
            reader,
            name: name.into(),
            column: column.into(),
        };
        raw.read_columns = vec![
            read(ColumnReader::Computed, "c", "m"),
            read(ColumnReader::Computed, "e", "a"),
            read(ColumnReader::Filter, "ix_f", "m"),
            read(ColumnReader::Filter, "ix_g", "a"),
        ];
        let index = |name: &str, column: &str, filter: Option<&str>| RawIndexColumn {
            is_disabled: false,
            ignore_dup_key: false,
            object_id: 10,
            index_name: name.into(),
            is_unique: false,
            kind: IndexKind::Nonclustered,
            filter: filter.map(str::to_owned),
            column: column.into(),
            is_included: false,
            is_descending: false,
            placement: Placement::Filegroup,
            filegroup: None,
        };
        raw.index_columns = vec![
            index("ix_c", "c", None),
            index("ix_f", "a", Some("([m] IS NOT NULL)")),
            index("ix_g", "a", Some("([a] IS NOT NULL)")),
        ];
        raw.key_columns = vec![key(10, "pk_t", true, 1, "id")];

        let pulled = assemble(&raw);

        let name = TableName::new("dbo", "t");
        let t = &pulled.schema.tables[&name];
        let errors = crate::validate::table(&name, t);
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(
            t.columns.keys().cloned().collect::<Vec<_>>(),
            [
                pbps_model::ColumnName::from("id"),
                pbps_model::ColumnName::from("a")
            ]
        );
        assert_eq!(
            t.computed.keys().cloned().collect::<Vec<_>>(),
            [pbps_model::ColumnName::from("e")]
        );
        assert_eq!(
            t.indexes
                .keys()
                .map(pbps_model::ObjectLocalName::raw)
                .collect::<Vec<_>>(),
            ["ix_g"]
        );
        for detail in [
            "t.c: the computed column reads column `m`, which was left out",
            "index `ix_c` is over column `c`, which was left out",
            "index `ix_f` is over column `m`, which was left out",
        ] {
            assert!(
                pulled.limitations.iter().any(|l| l.detail.contains(detail)),
                "{detail}: {:?}",
                pulled.limitations
            );
        }
        // Those three and `m` itself; nothing else.
        assert_eq!(pulled.limitations.len(), 4, "{:?}", pulled.limitations);
    }

    #[test]
    fn a_left_out_column_is_named_alone_or_in_a_list() {
        assert_eq!(
            left_out_columns_phrase(&BTreeSet::from(["m"])),
            "column `m`"
        );
        assert_eq!(
            left_out_columns_phrase(&BTreeSet::from(["m", "a"])),
            "columns `a`, `m`"
        );
    }

    /// #1186 left a key laid out against its kind's default out of the
    /// declarations, because none could spell the layout. Since #1178 the
    /// table's `clustered` selector spells it, so both shapes #1186 found are
    /// declared, with their foreign keys. A key no rowstore keyword spells is
    /// still left out, and so is a nonclustered key whose table's clustered
    /// index was left out: neither layout a declaration can write is that
    /// table.
    #[test]
    fn a_key_laid_out_either_way_is_declared_with_the_tables_layout() {
        let mut raw = RawCatalog::default();
        for (id, name) in [
            (1, "h"),
            (2, "u"),
            (3, "c"),
            (4, "m"),
            (5, "child"),
            (6, "l"),
        ] {
            raw.tables.push(raw_table(id, "dbo", name));
            raw.columns.push(raw_column(id, "id", "int"));
            raw.columns.push(raw_column(id, "code", "int"));
        }
        raw.key_columns = vec![
            // A nonclustered primary key on a heap.
            key(1, "pk_h", true, 2, "id"),
            // A nonclustered primary key beside a clustered unique constraint.
            key(2, "pk_u", true, 2, "id"),
            key(2, "uq_u_code", false, 1, "code"),
            // The control: the defaults for both kinds.
            key(3, "pk_c", true, 1, "id"),
            key(3, "uq_c_code", false, 2, "code"),
            // A kind neither keyword spells (a memory-optimized hash key).
            key(4, "pk_m", true, 7, "id"),
            key(4, "pk_m", true, 7, "code"),
            // A nonclustered key beside a clustered index that is left out.
            key(6, "pk_l", true, 2, "id"),
        ];
        raw.index_columns.push(RawIndexColumn {
            is_disabled: true,
            ignore_dup_key: false,
            object_id: 6,
            index_name: "cx_l".into(),
            is_unique: false,
            kind: IndexKind::Clustered,
            filter: None,
            column: "code".into(),
            is_included: false,
            is_descending: false,
            placement: Placement::Filegroup,
            filegroup: None,
        });
        for (name, ref_object_id, ref_table, ref_key, ref_column) in [
            ("fk_child_h", 1, "h", "pk_h", "id"),
            ("fk_child_u_code", 2, "u", "uq_u_code", "code"),
            ("fk_child_c", 3, "c", "pk_c", "id"),
            ("fk_child_l", 6, "l", "pk_l", "id"),
        ] {
            raw.foreign_key_columns.push(RawForeignKeyColumn {
                object_id: 5,
                constraint_name: name.into(),
                ref_schema: "dbo".into(),
                ref_table: ref_table.into(),
                ref_object_id,
                ref_key: Some(ref_key.into()),
                column: "id".into(),
                ref_column: ref_column.into(),
                on_delete: 0,
                on_update: 0,
                is_disabled: false,
                is_not_trusted: false,
                is_not_for_replication: false,
            });
        }

        let pulled = assemble(&raw);

        let table = |name: &str| &pulled.schema.tables[&TableName::new("dbo", name)];
        let pk = |name: &str| {
            Some(PrimaryKey {
                name: Some(name.into()),
                columns: vec!["id".into()],
                storage_parameters: Default::default(),
                filegroup: None,
            })
        };
        assert_eq!(table("h").primary_key, pk("pk_h"));
        assert_eq!(table("h").clustered, Some(Clustered::Heap));
        assert_eq!(table("u").primary_key, pk("pk_u"));
        assert!(table("u").unique.contains_key("uq_u_code"));
        assert_eq!(
            table("u").clustered,
            Some(Clustered::Unique("uq_u_code".into()))
        );
        // The control declares no layout at all: the default is not spelled.
        assert_eq!(table("c").primary_key, pk("pk_c"));
        assert!(table("c").unique.contains_key("uq_c_code"));
        assert_eq!(table("c").clustered, None);
        // Negative: what the selector cannot spell stays out.
        assert_eq!(table("m").primary_key, None);
        assert_eq!(table("l").primary_key, None);
        assert_eq!(table("l").clustered, None);
        assert!(table("l").indexes.is_empty());
        let child = &table("child").foreign_keys;
        assert_eq!(
            child
                .keys()
                .map(pbps_model::ObjectLocalName::raw)
                .collect::<Vec<_>>(),
            ["fk_child_c", "fk_child_h", "fk_child_u_code"]
        );
        for (name, detail) in [
            (
                "m",
                "primary key `pk_m` is backed by an index that is a hash index",
            ),
            ("l", "clustered index `cx_l` is disabled"),
            (
                "l",
                "primary key `pk_l` is nonclustered beside the clustered index `cx_l`, which was left out",
            ),
            ("child", "foreign key `fk_child_l` references key `pk_l`"),
        ] {
            assert!(
                pulled.limitations.iter().any(|l| {
                    l.target.object_name() == TableName::new("dbo", name)
                        && l.detail.contains(detail)
                }),
                "{detail}: {:?}",
                pulled.limitations
            );
        }
        // One limitation per key, index and foreign key, however many columns
        // each has; none for the three tables whose layout is declared.
        assert_eq!(pulled.limitations.len(), 4, "{:?}", pulled.limitations);
    }

    #[test]
    fn index_key_and_include_columns_are_kept_apart() {
        let mut raw = one_table_catalog();
        let base = RawIndexColumn {
            is_disabled: false,
            ignore_dup_key: false,
            object_id: 10,
            index_name: "ix_email".into(),
            is_unique: false,
            kind: IndexKind::Nonclustered,
            filter: Some("([email] IS NOT NULL)".into()),
            column: "email".into(),
            is_included: false,
            is_descending: true,
            placement: Placement::Filegroup,
            filegroup: None,
        };
        raw.index_columns.push(base.clone());
        raw.index_columns.push(RawIndexColumn {
            column: "status".into(),
            is_included: true,
            ..base
        });
        let p = assemble(&raw);
        let ix = &p.schema.tables[&TableName::new("dbo", "customer")].indexes["ix_email"];
        assert_eq!(ix.columns.len(), 1);
        assert!(ix.columns[0].descending);
        assert_eq!(ix.include, [pbps_model::ColumnName::from("status")]);
        assert_eq!(ix.filter.as_deref(), Some("[email] IS NOT NULL"));
    }

    /// A clustered rowstore index is declared, and named as the table's
    /// layout; before #1178 it was left out with a limitation. One per table
    /// even where two tables use the same index name.
    #[test]
    fn a_clustered_rowstore_index_is_declared_as_the_tables_layout() {
        let mut raw = one_table_catalog();
        // The key cannot be clustered too: one clustered index per table.
        raw.key_columns[0].index_type = 2;
        raw.tables.push(raw_table(20, "dbo", "archive"));
        raw.columns.push(raw_column(20, "id", "bigint"));
        let customer_index = RawIndexColumn {
            is_disabled: false,
            ignore_dup_key: false,
            object_id: 10,
            index_name: "cx_shared".into(),
            is_unique: false,
            kind: IndexKind::Clustered,
            filter: None,
            column: "id".into(),
            is_included: false,
            is_descending: false,
            placement: Placement::Filegroup,
            filegroup: None,
        };
        raw.index_columns.push(customer_index.clone());
        raw.index_columns.push(RawIndexColumn {
            column: "email".into(),
            is_descending: true,
            ..customer_index.clone()
        });
        raw.index_columns.push(RawIndexColumn {
            object_id: 20,
            ..customer_index
        });
        let p = assemble(&raw);
        assert!(p.limitations.is_empty(), "{:?}", p.limitations);
        for (table, columns) in [("customer", 2), ("archive", 1)] {
            let t = &p.schema.tables[&TableName::new("dbo", table)];
            assert_eq!(t.clustered, Some(Clustered::Index("cx_shared".into())));
            assert_eq!(t.indexes["cx_shared"].columns.len(), columns, "{table}");
        }
    }

    /// A clustered columnstore holds the rows, is left out, and so takes the
    /// nonclustered key beside it along: declared alone, the key would read
    /// as a heap's and bootstrap would build a rowstore heap (#1209 review).
    #[test]
    fn a_nonclustered_key_beside_a_clustered_columnstore_is_left_out() {
        let columnstore = |code: u8, name: &str| RawIndexColumn {
            is_disabled: false,
            ignore_dup_key: false,
            object_id: 10,
            index_name: name.into(),
            is_unique: false,
            kind: IndexKind::from_type_code(code),
            filter: None,
            column: "id".into(),
            is_included: false,
            is_descending: false,
            placement: Placement::Filegroup,
            filegroup: None,
        };
        let mut raw = one_table_catalog();
        raw.key_columns[0].index_type = 2;
        raw.index_columns.push(columnstore(5, "cci"));
        let p = assemble(&raw);
        let t = &p.schema.tables[&TableName::new("dbo", "customer")];
        assert_eq!(t.primary_key, None);
        assert_eq!(t.clustered, None);
        let said = p
            .limitations
            .iter()
            .map(|l| l.detail.clone())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            said.contains("`cci` is a clustered columnstore index"),
            "{said}"
        );
        assert!(
            said.contains(
                "primary key `pk_customer` is nonclustered beside the clustered index `cci`"
            ),
            "{said}"
        );
        // Negative: a nonclustered columnstore holds no rows and takes no key.
        let mut raw = one_table_catalog();
        raw.key_columns[0].index_type = 2;
        raw.index_columns.push(columnstore(6, "ncci"));
        let p = assemble(&raw);
        let t = &p.schema.tables[&TableName::new("dbo", "customer")];
        assert!(t.primary_key.is_some());
        assert_eq!(t.clustered, Some(Clustered::Heap));
    }

    fn base_of(
        index_type: u8,
        name: Option<&str>,
        is_primary: bool,
        placement: Placement,
    ) -> RawBase {
        RawBase {
            name: name.map(Into::into),
            index_type: Some(index_type),
            is_primary,
            is_unique_constraint: false,
            placement,
            filegroup: filegroup_of(placement),
        }
    }

    /// The filegroup a placement stands for in these fixtures: a user filegroup
    /// for an off-default one, and none named for the rest, which a test that
    /// is about names sets itself.
    fn filegroup_of(placement: Placement) -> Option<String> {
        (placement == Placement::OffDefaultFilegroup).then(|| "fgx".to_owned())
    }

    fn ix(object_id: i32, name: &str, is_unique: bool, placement: Placement) -> RawIndexColumn {
        RawIndexColumn {
            is_disabled: false,
            ignore_dup_key: false,
            object_id,
            index_name: name.into(),
            is_unique,
            kind: IndexKind::Nonclustered,
            filter: None,
            column: "id".into(),
            is_included: false,
            is_descending: false,
            placement,
            filegroup: filegroup_of(placement),
        }
    }

    fn details(p: &Pulled) -> String {
        p.limitations
            .iter()
            .map(|l| l.detail.clone())
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// A table whose base rows sit on a partition scheme is left out whole
    /// and the pull names the object holding them (DEC-1227.1). Declared in
    /// its place, a heap, a key or an index would be a different table:
    /// bootstrap builds it unpartitioned and nothing compares unequal after.
    /// Every kind of base owner is a case, and a foreign key into the table
    /// goes with it.
    #[test]
    fn a_table_on_a_partition_scheme_is_left_out_whole_and_names_its_owner() {
        let mut raw = RawCatalog::default();
        let bases = [
            (
                1,
                "cpk",
                base_of(1, Some("pk_cpk"), true, Placement::PartitionScheme),
            ),
            (
                2,
                "heap",
                base_of(0, None, false, Placement::PartitionScheme),
            ),
            (
                3,
                "cx",
                base_of(1, Some("cx_cx"), false, Placement::PartitionScheme),
            ),
            (
                4,
                "plain",
                base_of(1, Some("pk_plain"), true, Placement::Filegroup),
            ),
            (
                5,
                "cci",
                base_of(5, Some("cci_cci"), false, Placement::PartitionScheme),
            ),
        ];
        for (id, name, base) in bases {
            let mut t = raw_table(id, "dbo", name);
            t.base = base;
            raw.tables.push(t);
            raw.columns.push(raw_column(id, "id", "int"));
        }
        raw.key_columns = vec![
            key(1, "pk_cpk", true, 1, "id"),
            key(4, "pk_plain", true, 1, "id"),
        ];
        // The heap's nonclustered primary key is on a scheme of its own too.
        let mut pk_heap = key(2, "pk_heap", true, 2, "id");
        pk_heap.placement = Placement::PartitionScheme;
        raw.key_columns.push(pk_heap);
        let mut child = raw_table(6, "dbo", "child");
        child.base = base_of(0, None, false, Placement::Filegroup);
        raw.tables.push(child);
        raw.columns.push(raw_column(6, "id", "int"));
        raw.foreign_key_columns.push(RawForeignKeyColumn {
            object_id: 6,
            constraint_name: "fk_child_cpk".into(),
            ref_schema: "dbo".into(),
            ref_table: "cpk".into(),
            ref_object_id: 1,
            ref_key: Some("pk_cpk".into()),
            column: "id".into(),
            ref_column: "id".into(),
            on_delete: 0,
            on_update: 0,
            is_disabled: false,
            is_not_trusted: false,
            is_not_for_replication: false,
        });
        let p = assemble(&raw);
        let said = details(&p);
        for gone in ["cpk", "heap", "cx", "cci"] {
            assert!(
                !p.schema.tables.contains_key(&TableName::new("dbo", gone)),
                "{gone}: {said}"
            );
        }
        for (table, owner) in [
            ("cpk", "(clustered primary key `pk_cpk`)"),
            ("heap", "(a heap)"),
            ("cx", "(clustered index `cx_cx`)"),
            ("cci", "(clustered columnstore index `cci_cci`)"),
        ] {
            assert!(
                said.contains(&format!(
                    "dbo.{table}: its rows are on a partition scheme {owner}"
                )),
                "{table}: {said}"
            );
        }
        // Negative: the same shape on a filegroup is declared as it is today.
        let plain = &p.schema.tables[&TableName::new("dbo", "plain")];
        assert!(plain.primary_key.is_some());
        // The heap's key on a scheme of its own is named with it; the owner
        // is reported once, and the foreign key is no orphan.
        assert!(
            said.contains("also on a partition scheme: primary key `pk_heap`"),
            "{said}"
        );
        assert_eq!(said.matches("dbo.cpk: its rows").count(), 1, "{said}");
        let child = &p.schema.tables[&TableName::new("dbo", "child")];
        assert!(child.foreign_keys.is_empty());
        assert!(
            said.contains("references partitioned table dbo.cpk"),
            "{said}"
        );
    }

    /// A key or index on a partition scheme of its own, over ordinary base
    /// rows, is left out alone: the table stays with its supported siblings,
    /// and a foreign key bound to the member goes with it (DEC-1227.1).
    #[test]
    fn a_member_on_its_own_partition_scheme_is_left_out_and_the_table_kept() {
        let mut raw = RawCatalog::default();
        for (id, name) in [(1, "t"), (2, "u"), (3, "child")] {
            let mut t = raw_table(id, "dbo", name);
            t.base = base_of(1, Some("cx_base"), false, Placement::Filegroup);
            raw.tables.push(t);
            raw.columns.push(raw_column(id, "id", "int"));
        }
        let mut uq = key(1, "uq_t", false, 2, "id");
        uq.placement = Placement::PartitionScheme;
        let mut pk_heap = key(2, "pk_u", true, 2, "id");
        pk_heap.placement = Placement::PartitionScheme;
        raw.key_columns = vec![uq, pk_heap];
        raw.index_columns = vec![
            ix(1, "ix_ps", false, Placement::PartitionScheme),
            ix(1, "ix_fg", false, Placement::Filegroup),
            ix(1, "ux_ps", true, Placement::PartitionScheme),
            // The same name on another table is another index.
            ix(2, "ix_ps", false, Placement::PartitionScheme),
        ];
        raw.foreign_key_columns.push(RawForeignKeyColumn {
            object_id: 3,
            constraint_name: "fk_child_ux".into(),
            ref_schema: "dbo".into(),
            ref_table: "t".into(),
            ref_object_id: 1,
            ref_key: Some("ux_ps".into()),
            column: "id".into(),
            ref_column: "id".into(),
            on_delete: 0,
            on_update: 0,
            is_disabled: false,
            is_not_trusted: false,
            is_not_for_replication: false,
        });
        let p = assemble(&raw);
        let said = details(&p);
        let t = &p.schema.tables[&TableName::new("dbo", "t")];
        assert!(t.unique.is_empty(), "{said}");
        assert_eq!(
            t.indexes.keys().map(|k| k.raw()).collect::<Vec<_>>(),
            ["ix_fg"]
        );
        let u = &p.schema.tables[&TableName::new("dbo", "u")];
        assert_eq!(u.primary_key, None);
        assert!(u.indexes.is_empty());
        for what in [
            "dbo.t: unique constraint `uq_t` is on a partition scheme",
            "dbo.t: index `ix_ps` is on a partition scheme",
            "dbo.t: unique index `ux_ps` is on a partition scheme",
            "dbo.u: primary key `pk_u` is on a partition scheme",
            "dbo.u: index `ix_ps` is on a partition scheme",
            "foreign key `fk_child_ux` references unique index `ux_ps` of dbo.t",
        ] {
            assert!(said.contains(what), "{what}: {said}");
        }
        // Negative: nothing says the tables or the filegroup index went.
        assert!(!said.contains("ix_fg"), "{said}");
        assert!(
            !said.contains("its rows are on a partition scheme"),
            "{said}"
        );
    }

    /// A placement the catalog did not answer for is not a filegroup and not
    /// a scheme: it is reported as unreadable, for a table's rows and for a
    /// member alike, and never declared as ordinary (#1227).
    #[test]
    fn an_unreadable_placement_is_neither_a_filegroup_nor_a_scheme() {
        let mut raw = RawCatalog::default();
        let mut gone = raw_table(1, "dbo", "gone");
        gone.base = RawBase::unreadable();
        let kept = raw_table(2, "dbo", "kept");
        raw.tables.extend([gone, kept]);
        raw.columns
            .extend([raw_column(1, "id", "int"), raw_column(2, "id", "int")]);
        raw.index_columns
            .push(ix(2, "ix_unseen", false, Placement::Unreadable));
        let p = assemble(&raw);
        let said = details(&p);
        assert!(!p.schema.tables.contains_key(&TableName::new("dbo", "gone")));
        assert!(
            said.contains("dbo.gone: where its rows are stored cannot be read"),
            "{said}"
        );
        assert!(
            p.schema.tables[&TableName::new("dbo", "kept")]
                .indexes
                .is_empty()
        );
        assert!(
            said.contains(
                "dbo.kept: index `ix_unseen` has a storage placement that cannot be read"
            ),
            "{said}"
        );
        assert!(!said.contains("is on a partition scheme"), "{said}");
        assert!(
            !said.contains("its rows are on a partition scheme"),
            "{said}"
        );
    }

    /// A dependent of a table left out for an unreadable placement says so; it
    /// is not told the table is partitioned, which nobody knows (#1227). The
    /// partitioned table keeps its own word, and a module over either is
    /// inventoried with a reason that names both.
    #[test]
    fn a_dependent_of_an_unreadable_table_is_not_told_it_is_partitioned() {
        let mut raw = RawCatalog::default();
        let mut unseen = raw_table(1, "dbo", "unseen");
        unseen.base = RawBase::unreadable();
        let mut parted = raw_table(2, "dbo", "parted");
        parted.base = base_of(1, Some("pk_parted"), true, Placement::PartitionScheme);
        let child = raw_table(3, "dbo", "child");
        raw.tables.extend([unseen, parted, child]);
        for id in 1..=3 {
            raw.columns.push(raw_column(id, "id", "int"));
        }
        for (name, referenced, table) in [("fk_unseen", 1, "unseen"), ("fk_parted", 2, "parted")] {
            raw.foreign_key_columns.push(RawForeignKeyColumn {
                object_id: 3,
                constraint_name: name.into(),
                ref_schema: "dbo".into(),
                ref_table: table.into(),
                ref_object_id: referenced,
                ref_key: None,
                column: "id".into(),
                ref_column: "id".into(),
                on_delete: 0,
                on_update: 0,
                is_disabled: false,
                is_not_trusted: false,
                is_not_for_replication: false,
            });
        }
        let said = details(&assemble(&raw));
        assert!(
            said.contains(
                "foreign key `fk_unseen` references table whose storage placement cannot be \
                 read dbo.unseen"
            ),
            "{said}"
        );
        assert!(
            said.contains("foreign key `fk_parted` references partitioned table dbo.parted"),
            "{said}"
        );
        // Negative: neither word leaks onto the other's dependent.
        assert!(
            !said.contains("references partitioned table dbo.unseen"),
            "{said}"
        );
        assert!(
            !said.contains("table whose storage placement cannot be read dbo.parted"),
            "{said}"
        );
    }

    /// A system-versioned table whose rows sit on a partition scheme goes
    /// with its history; a history on one takes its table; an ordinary pair
    /// is untouched (DEC-1227.1).
    #[test]
    fn a_versioned_pair_with_a_partitioned_side_is_left_out_whole() {
        let ok = assemble(&versioned_pair());
        assert!(ok.schema.tables.contains_key(&TableName::new("dbo", "t")));

        let mut current_side = versioned_pair();
        current_side.tables[0].base = base_of(1, Some("pk_t"), true, Placement::PartitionScheme);
        let p = assemble(&current_side);
        let said = details(&p);
        assert!(p.schema.tables.is_empty(), "{said}");
        assert!(
            said.contains("dbo.t: its rows are on a partition scheme"),
            "{said}"
        );
        assert!(
            said.contains("hist.t_history: the history table of dbo.t, which was left out"),
            "{said}"
        );

        let mut history_side = versioned_pair();
        history_side.tables[1].base =
            base_of(1, Some("ix_t_history"), false, Placement::PartitionScheme);
        let p = assemble(&history_side);
        assert!(p.schema.tables.is_empty(), "{:?}", p.schema.tables.keys());
        // The notice names the object that holds the history's rows.
        assert!(
            details(&p).contains(
                "history table hist.t_history has its rows (clustered index `ix_t_history`) \
                 on a partition scheme"
            ),
            "{}",
            details(&p)
        );

        // Negative: a history base nobody could read is not called partitioned,
        // and is still named by its holder.
        let mut unseen = versioned_pair();
        unseen.tables[1].base = base_of(1, Some("ix_t_history"), false, Placement::Unreadable);
        let said = details(&assemble(&unseen));
        assert!(
            said.contains(
                "history table hist.t_history has rows (clustered index `ix_t_history`) \
                 whose storage placement cannot be read"
            ),
            "{said}"
        );
        assert!(!said.contains("on a partition scheme"), "{said}");

        // Negative: a history on an off-default filegroup is no obstacle.
        let mut off = versioned_pair();
        off.tables[1].base = base_of(
            1,
            Some("ix_t_history"),
            false,
            Placement::OffDefaultFilegroup,
        );
        assert!(
            assemble(&off)
                .schema
                .tables
                .contains_key(&TableName::new("dbo", "t"))
        );
    }

    /// The three answers a data space type gives (#1227): only `PS` is a
    /// scheme, no row at all is unreadable, and the in-memory space of a
    /// memory-optimized table (`FX`, measured with `data_space_id = 0`) is
    /// neither, so such a table keeps the reading it had.
    #[test]
    fn only_a_partition_scheme_or_a_missing_data_space_stops_a_declaration() {
        for (code, expected) in [
            (Some("PS"), Placement::PartitionScheme),
            (Some("FG"), Placement::Filegroup),
            (Some("FGN"), Placement::OffDefaultFilegroup),
            (Some("FX"), Placement::Filegroup),
            (None, Placement::Unreadable),
        ] {
            assert_eq!(Placement::from_data_space(code), expected, "{code:?}");
        }
        let mut raw = RawCatalog::default();
        let mut t = raw_table(1, "dbo", "mem");
        t.base = base_of(0, None, false, Placement::from_data_space(Some("FX")));
        raw.tables.push(t);
        raw.columns.push(raw_column(1, "id", "int"));
        assert!(
            assemble(&raw)
                .schema
                .tables
                .contains_key(&TableName::new("dbo", "mem"))
        );
    }

    /// A table, key or index on a filegroup that is not the database's default
    /// is declared with it and draws no notice (DEC-2813.1, which replaces
    /// DEC-1227.1's for these objects). A nonclustered object names its own only
    /// where it is not beside its table's rows, so one on the default filegroup
    /// under a table elsewhere has to say so, and one beside the table's rows
    /// says nothing. The clustered object never does: it is the table's rows.
    #[test]
    fn an_off_default_filegroup_is_declared_and_only_where_it_differs_from_the_tables() {
        let named = |mut k: RawKeyColumn, fg: &str| {
            k.filegroup = Some(fg.to_owned());
            k
        };
        let on = |mut i: RawIndexColumn, fg: &str| {
            i.filegroup = Some(fg.to_owned());
            i
        };
        let mut raw = RawCatalog::default();
        for (id, name, base) in [
            (
                1,
                "heap",
                base_of(0, None, false, Placement::OffDefaultFilegroup),
            ),
            (
                2,
                "cpk",
                base_of(1, Some("pk_cpk"), true, Placement::OffDefaultFilegroup),
            ),
            (3, "plain", base_of(0, None, false, Placement::Filegroup)),
            (4, "members", base_of(0, None, false, Placement::Filegroup)),
        ] {
            let mut t = raw_table(id, "dbo", name);
            t.base = base;
            if id >= 3 {
                t.base.filegroup = Some("PRIMARY".to_owned());
            }
            raw.tables.push(t);
            raw.columns.push(raw_column(id, "id", "int"));
        }
        // The clustered base is a key of its table too, on the table's own.
        raw.key_columns = vec![
            named(key(4, "uq_m", false, 2, "id"), "fgx"),
            named(key(2, "pk_cpk", true, 1, "id"), "fgx"),
            named(key(3, "uq_p", false, 2, "id"), "PRIMARY"),
        ];
        raw.index_columns = vec![
            on(ix(4, "ix_a", false, Placement::OffDefaultFilegroup), "fgx"),
            on(ix(4, "ix_c", false, Placement::Filegroup), "PRIMARY"),
            // Beside the table's rows on fgx: nothing to say. Back on the
            // default while the rows are elsewhere: it has to.
            on(
                ix(1, "ix_beside", false, Placement::OffDefaultFilegroup),
                "fgx",
            ),
            on(ix(1, "ix_home", false, Placement::Filegroup), "PRIMARY"),
        ];
        let p = assemble(&raw);
        for name in ["heap", "cpk", "plain", "members"] {
            assert!(
                p.schema.tables.contains_key(&TableName::new("dbo", name)),
                "{name} is still declared"
            );
        }
        assert!(p.limitations.is_empty(), "{}", details(&p));
        assert!(p.warnings.is_empty(), "{:?}", p.warnings);
        assert!(p.catalog_notices.is_empty(), "{:?}", p.catalog_notices);
        let table = |n: &str| &p.schema.tables[&TableName::new("dbo", n)];
        let fg = |f: &Option<pbps_model::Filegroup>| f.as_ref().map(|f| f.to_string());
        assert_eq!(fg(&table("heap").filegroup).as_deref(), Some("fgx"));
        assert_eq!(fg(&table("cpk").filegroup).as_deref(), Some("fgx"));
        assert_eq!(
            fg(&table("cpk").primary_key.as_ref().unwrap().filegroup),
            None
        );
        assert_eq!(fg(&table("heap").indexes["ix_beside"].filegroup), None);
        assert_eq!(
            fg(&table("heap").indexes["ix_home"].filegroup).as_deref(),
            Some("PRIMARY")
        );
        assert_eq!(fg(&table("members").filegroup), None);
        assert_eq!(
            fg(&table("members").unique["uq_m"].filegroup).as_deref(),
            Some("fgx")
        );
        assert_eq!(
            fg(&table("members").indexes["ix_a"].filegroup).as_deref(),
            Some("fgx")
        );
        // Negative: on the default filegroup, beside rows that are too, nothing
        // is written, whatever the name the engine gives that filegroup.
        assert_eq!(fg(&table("members").indexes["ix_c"].filegroup), None);
        assert_eq!(fg(&table("plain").filegroup), None);
        assert_eq!(fg(&table("plain").unique["uq_p"].filegroup), None);
    }

    /// Whether an object sits where its table's rows do is decided by the
    /// filegroup's identity, which the one catalog spells one way: exactly.
    /// On a case-sensitive database `fgx` and `FGX` are two filegroups, so an
    /// index on the other one has to say so, or a rebuild would move it
    /// (DEC-2813.1).
    #[test]
    fn an_object_is_beside_its_rows_only_on_the_very_same_filegroup() {
        let rows = "fgx".to_owned();
        let own = |name: &str| own_filegroup(&Some(name.to_owned()), Some(&rows));
        assert_eq!(own("fgx"), None, "the same filegroup writes nothing");
        assert_eq!(
            own("FGX").as_ref().map(|f| f.to_string()).as_deref(),
            Some("FGX"),
            "a case-distinct filegroup is another one"
        );
        assert_eq!(
            own("other").as_ref().map(|f| f.to_string()).as_deref(),
            Some("other")
        );
        // Without rows to compare to (a view's index), the object's own is
        // written; with no filegroup of its own, nothing is.
        assert!(own_filegroup(&Some("fgx".into()), None).is_some());
        assert_eq!(own_filegroup(&None, Some(&rows)), None);

        let on = |mut i: RawIndexColumn, fg: &str| {
            i.filegroup = Some(fg.to_owned());
            i
        };
        let mut raw = RawCatalog::default();
        let mut t = raw_table(1, "dbo", "t");
        t.base = base_of(0, None, false, Placement::OffDefaultFilegroup);
        t.base.filegroup = Some("fgx".to_owned());
        raw.tables.push(t);
        raw.columns.push(raw_column(1, "id", "int"));
        raw.index_columns = vec![
            on(
                ix(1, "ix_same", false, Placement::OffDefaultFilegroup),
                "fgx",
            ),
            on(
                ix(1, "ix_twin", false, Placement::OffDefaultFilegroup),
                "FGX",
            ),
        ];
        let p = assemble(&raw);
        let indexes = &p.schema.tables[&TableName::new("dbo", "t")].indexes;
        assert!(indexes["ix_same"].filegroup.is_none());
        assert_eq!(
            indexes["ix_twin"]
                .filegroup
                .as_ref()
                .map(|f| f.to_string())
                .as_deref(),
            Some("FGX")
        );
    }

    /// A base the pull leaves out has no declaration to carry a filegroup: a
    /// clustered columnstore base, or a disabled clustered one, is reported as
    /// the limitation it is and the table is not placed by it. A clustered
    /// index the declarations keep is the base, and places its table
    /// (DEC-2813.1). A system-versioned table's history is still noticed:
    /// the engine builds it, and the declarations hold no placement for it.
    #[test]
    fn a_base_the_pull_leaves_out_does_not_place_its_table_and_a_history_is_noticed() {
        let mut raw = RawCatalog::default();
        for (id, name, base) in [
            (
                1,
                "cci_only",
                base_of(5, Some("cci_a"), false, Placement::OffDefaultFilegroup),
            ),
            (
                3,
                "disabled",
                base_of(1, Some("cx_d"), false, Placement::OffDefaultFilegroup),
            ),
            (
                4,
                "kept",
                base_of(1, Some("cx_k"), false, Placement::OffDefaultFilegroup),
            ),
        ] {
            let mut t = raw_table(id, "dbo", name);
            t.base = base;
            raw.tables.push(t);
            raw.columns.push(raw_column(id, "id", "int"));
        }
        let mut cci_a = ix(1, "cci_a", false, Placement::OffDefaultFilegroup);
        cci_a.kind = IndexKind::Unmodelled(5);
        let mut cx_d = ix(3, "cx_d", false, Placement::OffDefaultFilegroup);
        cx_d.kind = IndexKind::Clustered;
        cx_d.is_disabled = true;
        let mut cx_k = ix(4, "cx_k", false, Placement::OffDefaultFilegroup);
        cx_k.kind = IndexKind::Clustered;
        raw.index_columns = vec![cci_a, cx_d, cx_k];
        let p = assemble(&raw);
        let said = details(&p);
        assert!(said.contains("index `cci_a` is"), "{said}");
        assert!(
            said.contains("clustered index `cx_d` is disabled"),
            "{said}"
        );
        let table = |n: &str| &p.schema.tables[&TableName::new("dbo", n)];
        assert!(table("cci_only").filegroup.is_none());
        assert!(table("disabled").filegroup.is_none());
        // Negative: a clustered index the declarations keep is the base.
        assert_eq!(
            table("kept")
                .filegroup
                .as_ref()
                .map(|f| f.to_string())
                .as_deref(),
            Some("fgx")
        );
        assert!(p.catalog_notices.is_empty(), "{:?}", p.catalog_notices);

        // The history table of a system-versioned table, off the default.
        let mut raw = RawCatalog::default();
        let mut current = raw_table(10, "dbo", "orders");
        current.temporal_type = 2;
        current.history_table_id = Some(11);
        current.period = Some(("valid_from".to_owned(), "valid_to".to_owned()));
        let mut history = raw_table(11, "dbo", "orders_history");
        history.temporal_type = 1;
        history.base = base_of(0, None, false, Placement::OffDefaultFilegroup);
        raw.tables.extend([current, history]);
        raw.columns.push(raw_column(10, "id", "int"));
        raw.columns.push(raw_column(11, "id", "int"));
        let notice = filegroup_notice(&raw, 10, &TableName::new("dbo", "orders"));
        let notice = notice.expect("the history table is noticed");
        assert!(
            notice.contains("dbo.orders: its history table sits on a filegroup other than"),
            "{notice}"
        );
        // Negative: one on the default draws nothing.
        raw.tables[1].base = base_of(0, None, false, Placement::Filegroup);
        assert!(filegroup_notice(&raw, 10, &TableName::new("dbo", "orders")).is_none());
    }

    /// A trigger whose parent was left out for its placement is told why, in
    /// the parent's own terms: a scheme is established, an unreadable placement
    /// is not, and the reason asserts the first only for the first (DEC-1227.1).
    #[test]
    fn a_trigger_on_a_table_left_out_for_its_placement_names_which() {
        let mut raw = RawCatalog::default();
        for (id, name, placement) in [
            (1, "parted", Placement::PartitionScheme),
            (2, "unseen", Placement::Unreadable),
            (3, "plain", Placement::Filegroup),
        ] {
            let mut t = raw_table(id, "dbo", name);
            t.base = base_of(0, None, false, placement);
            raw.tables.push(t);
            raw.columns.push(raw_column(id, "id", "int"));
            let trigger = RawModule {
                object_id: 100 + id,
                parent_object_id: Some(id),
                schema: "dbo".into(),
                name: format!("tr_{name}"),
                kind: ModuleKind::Trigger,
                definition: Some(format!(
                    "CREATE TRIGGER dbo.tr_{name} ON dbo.{name} AFTER INSERT AS SELECT 1;"
                )),
                parent: Some(("dbo".into(), name.into())),
                requires_bound_references: false,
                schema_bound: false,
                clr: false,
                default_set_options: true,
            };
            raw.modules.push(trigger);
        }
        let p = assemble(&raw);
        let why = |trigger: &str| {
            p.unmanaged_modules
                .iter()
                .find(|m| m.target.object_name() == TableName::new("dbo", trigger))
                .map(|m| m.why.clone())
                .unwrap_or_default()
        };
        let parted = why("tr_parted");
        assert!(parted.contains("on a partition scheme"), "{parted}");
        let unseen = why("tr_unseen");
        assert!(
            unseen.contains("storage placement that cannot be read"),
            "{unseen}"
        );
        // Negative: neither word leaks onto the other's trigger.
        assert!(!unseen.contains("partition scheme"), "{unseen}");
        assert!(!parted.contains("cannot be read"), "{parted}");
        // Negative: a trigger on a table that is declared is declared.
        assert!(
            p.schema
                .modules
                .contains_key(&"dbo.plain.tr_plain".parse().unwrap())
        );
        assert_eq!(p.unmanaged_modules.len(), 2);
    }

    /// A module bound at creation to a table left out for its partitioning
    /// is inventoried with it, not declared against a table the declarations
    /// do not list.
    #[test]
    fn a_module_over_a_partitioned_table_is_inventoried_with_it() {
        let mut raw = RawCatalog::default();
        let mut t = raw_table(1, "dbo", "t");
        t.base = base_of(0, None, false, Placement::PartitionScheme);
        raw.tables.push(t);
        raw.columns.push(raw_column(1, "id", "int"));
        raw.modules.push(RawModule {
            object_id: 100,
            parent_object_id: None,
            schema: "dbo".into(),
            name: "v".into(),
            kind: ModuleKind::View,
            definition: Some("CREATE VIEW dbo.v WITH SCHEMABINDING AS SELECT id FROM dbo.t".into()),
            parent: None,
            requires_bound_references: true,
            schema_bound: true,
            clr: false,
            default_set_options: true,
        });
        raw.object_dependencies.push(RawObjectDependency {
            referencing_object_id: 100,
            referenced_object_id: 1,
        });
        let p = assemble(&raw);
        assert!(p.schema.modules.is_empty());
        assert_eq!(p.unmanaged_modules.len(), 1);
        assert!(
            p.unmanaged_modules[0]
                .why
                .contains("partitioned or unreadable-placement table"),
            "{:?}",
            p.unmanaged_modules[0]
        );
    }

    /// Negative: a disabled clustered index leaves the table's rows
    /// unreadable, which no declaration says, so it is reported rather than
    /// declared as an ordinary clustered index bootstrap would build enabled.
    #[test]
    fn a_disabled_clustered_index_is_reported_and_left_out() {
        let mut raw = one_table_catalog();
        raw.key_columns[0].index_type = 2;
        raw.index_columns.push(RawIndexColumn {
            is_disabled: true,
            ignore_dup_key: false,
            object_id: 10,
            index_name: "cx_customer".into(),
            is_unique: false,
            kind: IndexKind::Clustered,
            filter: None,
            column: "id".into(),
            is_included: false,
            is_descending: false,
            placement: Placement::Filegroup,
            filegroup: None,
        });
        let p = assemble(&raw);
        let t = &p.schema.tables[&TableName::new("dbo", "customer")];
        assert!(t.indexes.is_empty());
        // And the nonclustered key beside it goes too: declared without the
        // index, it would read as the clustered one, or as a heap's.
        assert_eq!(t.primary_key, None);
        assert_eq!(t.clustered, None);
        let said = p
            .limitations
            .iter()
            .map(|l| l.detail.clone())
            .collect::<Vec<_>>()
            .join("\n");
        assert_eq!(p.limitations.len(), 2, "{said}");
        assert!(said.contains("`cx_customer` is disabled"), "{said}");
        assert!(
            said.contains("primary key `pk_customer` is nonclustered"),
            "{said}"
        );
    }

    /// A clustered columnstore is the case that used to pass silently: it is
    /// not `type = 1`, so the old clustered flag called it "not clustered" and
    /// the index was written into the declarations as an ordinary rowstore one.
    #[test]
    fn a_physical_index_kind_the_model_cannot_express_is_named_and_left_out() {
        // Through `from_type_code`, so the test pins the catalog's reading of
        // `sys.indexes.type` and not only the assembler's use of it.
        let column = |name: &str, type_code: u8| RawIndexColumn {
            is_disabled: false,
            ignore_dup_key: false,
            object_id: 10,
            index_name: name.into(),
            is_unique: false,
            kind: IndexKind::from_type_code(type_code),
            filter: None,
            column: "email".into(),
            is_included: false,
            is_descending: false,
            placement: Placement::Filegroup,
            filegroup: None,
        };
        let mut raw = one_table_catalog();
        raw.index_columns.push(column("cci", 5));
        raw.index_columns.push(column("xi", 3));
        // A type this build has never heard of is still not an ordinary index.
        raw.index_columns.push(column("zi", 9));
        // Negative case: the one kind the model does express is kept, and
        // costs no limitation.
        raw.index_columns.push(column("ix_email", 2));

        let p = assemble(&raw);
        let indexes = &p.schema.tables[&TableName::new("dbo", "customer")].indexes;
        assert_eq!(
            indexes
                .keys()
                .map(pbps_model::ObjectLocalName::raw)
                .collect::<Vec<_>>(),
            ["ix_email"]
        );
        assert_eq!(p.limitations.len(), 3, "{:?}", p.limitations);
        let said = p
            .limitations
            .iter()
            .map(|l| l.detail.clone())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            said.contains("`cci` is a clustered columnstore index"),
            "{said}"
        );
        assert!(said.contains("`xi` is an XML index"), "{said}");
        assert!(said.contains("`zi` is of `sys.indexes.type` 9"), "{said}");
        assert!(!said.contains("ix_email"), "{said}");
    }

    #[test]
    fn only_the_rowstore_types_read_as_expressible_indexes() {
        assert_eq!(IndexKind::from_type_code(1), IndexKind::Clustered);
        assert_eq!(IndexKind::from_type_code(2), IndexKind::Nonclustered);
        for code in [3, 4, 5, 6, 7, 9] {
            assert_eq!(
                IndexKind::from_type_code(code),
                IndexKind::Unmodelled(code),
                "type {code}"
            );
        }
    }

    /// Rows for tables outside the managed set (dropped between queries, or
    /// pbps's own state tables) must not invent entries.
    #[test]
    fn rows_for_unknown_tables_are_ignored() {
        let mut raw = one_table_catalog();
        raw.columns.push(raw_column(99, "ghost", "int"));
        raw.checks.push(RawCheck {
            is_disabled: false,
            is_not_trusted: false,
            is_not_for_replication: false,
            object_id: 99,
            constraint_object_id: 199,
            name: "ck_ghost".into(),
            definition: "(1=1)".into(),
        });
        let p = assemble(&raw);
        assert_eq!(p.schema.tables.len(), 1);
    }

    #[test]
    fn catalog_local_keys_keep_raw_names_and_do_not_omit_their_shown_lookalikes() {
        const RAW: &str = "part\nline\\slash\u{200b}";
        const SHOWN: &str = r"part\nline\\slash\u{200b}";
        let mut raw = RawCatalog {
            tables: vec![raw_table(1, "dbo", "child"), raw_table(2, "dbo", "parent")],
            columns: vec![
                raw_column(1, "id", "int"),
                raw_column(1, "extra", "int"),
                raw_column(2, "id", "int"),
            ],
            key_columns: vec![
                key(1, &format!("pk{RAW}"), true, 1, "id"),
                key(2, "pk_parent", true, 1, "id"),
            ],
            ..Default::default()
        };
        for (i, text) in [RAW, SHOWN].into_iter().enumerate() {
            let column = if text == RAW { "extra" } else { "id" };
            raw.key_columns
                .push(key(1, &format!("uq{text}"), false, 2, column));
            raw.foreign_key_columns.push(RawForeignKeyColumn {
                object_id: 1,
                constraint_name: format!("fk{text}").into(),
                ref_schema: "dbo".into(),
                ref_table: "parent".into(),
                ref_object_id: 2,
                ref_key: Some("pk_parent".into()),
                column: column.into(),
                ref_column: "id".into(),
                on_delete: 0,
                on_update: 0,
                is_disabled: false,
                is_not_trusted: false,
                is_not_for_replication: false,
            });
            raw.checks.push(RawCheck {
                object_id: 1,
                constraint_object_id: 100 + i as i32,
                name: format!("ck{text}").into(),
                definition: format!("[{column}] > 0"),
                is_disabled: false,
                is_not_trusted: false,
                is_not_for_replication: false,
            });
            raw.check_columns.push(RawCheckColumn {
                constraint_object_id: 100 + i as i32,
                column: column.into(),
            });
            raw.index_columns.push(RawIndexColumn {
                object_id: 1,
                index_name: format!("ix{text}").into(),
                is_unique: false,
                kind: IndexKind::Nonclustered,
                filter: Some(format!("[{column}] > 0")),
                column: column.into(),
                is_included: false,
                is_descending: false,
                is_disabled: false,
                ignore_dup_key: false,
                placement: Placement::Filegroup,
                filegroup: None,
            });
            raw.read_columns.push(RawReadColumn {
                object_id: 1,
                reader: ColumnReader::Filter,
                name: format!("ix{text}"),
                column: column.into(),
            });
        }
        let child = TableName::new("dbo", "child");
        let pulled = assemble(&raw);
        let table = &pulled.schema.tables[&child];
        assert_eq!(
            table
                .primary_key
                .as_ref()
                .unwrap()
                .name
                .as_ref()
                .unwrap()
                .raw(),
            format!("pk{RAW}")
        );
        for text in [RAW, SHOWN] {
            assert!(table.unique.contains_key(format!("uq{text}").as_str()));
            assert!(
                table
                    .foreign_keys
                    .contains_key(format!("fk{text}").as_str())
            );
            assert!(table.checks.contains_key(format!("ck{text}").as_str()));
            assert!(table.indexes.contains_key(format!("ix{text}").as_str()));
        }
        // One omitted input removes only its own named readers, never an
        // unrelated object whose literal name resembles its display spelling.
        raw.columns[1].type_name = "not_a_modelled_type".into();
        let pulled = assemble(&raw);
        let table = &pulled.schema.tables[&child];
        for (prefix, keys) in [
            ("uq", table.unique.keys().collect::<Vec<_>>()),
            ("fk", table.foreign_keys.keys().collect()),
            ("ck", table.checks.keys().collect()),
            ("ix", table.indexes.keys().collect()),
        ] {
            assert_eq!(
                keys.iter().map(|n| n.raw()).collect::<Vec<_>>(),
                vec![format!("{prefix}{SHOWN}")]
            );
        }
        assert!(
            pulled.warnings.iter().all(|message| !message.contains(RAW)),
            "{:?}",
            pulled.warnings
        );
    }
}

#[cfg(test)]
mod module_tests {
    use super::*;

    fn catalog_with(modules: Vec<RawModule>) -> RawCatalog {
        let mut c = raw_one_table();
        c.modules = modules;
        c
    }

    fn raw_one_table() -> RawCatalog {
        RawCatalog {
            tables: vec![RawTable {
                object_id: 1,
                schema: "dbo".into(),
                name: "t".into(),
                temporal_type: 0,
                has_period: false,
                ledger_type: 0,
                is_dropped_ledger_table: false,
                ledger_view_id: None,
                history_table_id: None,
                retention: None,
                period: None,
                compression: None,
                base: RawBase::heap(),
            }],
            columns: vec![RawColumn {
                object_id: 1,
                name: "id".into(),
                type_name: "int".into(),
                max_length: 4,
                precision: 10,
                scale: 0,
                is_nullable: false,
                is_computed: false,
                is_user_defined_type: false,
                identity: None,
                default: None,
                default_constraint: None,
                collation: None,
                computed_definition: None,
                computed_persisted: false,
                generated_always_type: 0,
                is_hidden: false,
            }],
            ..Default::default()
        }
    }

    fn module(schema: &str, name: &str, kind: ModuleKind, definition: Option<&str>) -> RawModule {
        RawModule {
            object_id: 100,
            parent_object_id: None,
            schema: schema.into(),
            name: name.into(),
            kind,
            definition: definition.map(str::to_owned),
            parent: None,
            requires_bound_references: kind == ModuleKind::View,
            // The catalog's flag, which a real read gets from
            // `sys.sql_modules`; the fixtures spell the clause in the text.
            schema_bound: definition
                .is_some_and(|d| d.to_ascii_uppercase().contains("SCHEMABINDING")),
            clr: false,
            default_set_options: true,
        }
    }

    #[test]
    fn a_module_round_trip_checks_its_raw_catalog_name() {
        let part = "x\n\\\u{200b}";
        let definition = format!("CREATE VIEW [app].[{part}] AS SELECT 1 AS n");
        let raw = RawCatalog {
            modules: vec![module("app", part, ModuleKind::View, Some(&definition))],
            ..Default::default()
        };
        let pulled = assemble(&raw);
        let id = pbps_model::ModuleId::Named(TableName::new("app", part));
        assert!(pulled.schema.modules.contains_key(&id), "{pulled:?}");
        assert!(
            !pulled
                .schema
                .modules
                .contains_key(&id.shown().to_string().parse().unwrap())
        );
    }

    #[test]
    fn ledger_tables_their_history_and_their_views_are_reported_instead_of_managed() {
        let base = raw_one_table();
        let mut raw = RawCatalog::default();
        // (id, name, ledger_type, dropped, ledger view id)
        for (id, name, ledger_type, dropped, view) in [
            (1, "acct", 2, false, Some(101)),
            (2, "MSSQL_LedgerHistoryFor_1", 1, false, None),
            (3, "audit_log", 3, false, Some(103)),
            (4, "MSSQL_DroppedLedgerTable_gone_0A", 3, true, Some(104)),
            (5, "plain", 0, false, None),
        ] {
            let mut table = base.tables[0].clone();
            table.object_id = id;
            table.name = name.into();
            table.ledger_type = ledger_type;
            table.is_dropped_ledger_table = dropped;
            table.ledger_view_id = view;
            raw.tables.push(table);
            let mut column = base.columns[0].clone();
            column.object_id = id;
            raw.columns.push(column);
        }
        raw.foreign_key_columns.push(RawForeignKeyColumn {
            object_id: 5,
            constraint_name: "fk_plain_acct".into(),
            ref_schema: "dbo".into(),
            ref_table: "acct".into(),
            ref_object_id: 0,
            ref_key: None,
            column: "id".into(),
            ref_column: "id".into(),
            on_delete: 0,
            on_update: 0,
            is_disabled: false,
            is_not_trusted: false,
            is_not_for_replication: false,
        });
        let mut modules = Vec::new();
        for (id, name, source) in [
            (101, "acct_Ledger", "acct"),
            (103, "audit_log_Ledger", "audit_log"),
            (
                104,
                "MSSQL_DroppedLedgerView_gone_0B",
                "MSSQL_DroppedLedgerTable_gone_0A",
            ),
            (110, "v_acct", "acct"),
        ] {
            let mut view = module(
                "dbo",
                name,
                ModuleKind::View,
                Some(&format!(
                    "CREATE VIEW dbo.{name} AS SELECT id FROM dbo.{source}"
                )),
            );
            view.object_id = id;
            modules.push(view);
        }
        raw.modules = modules;
        raw.object_dependencies = [(101, 1), (101, 2), (103, 3), (104, 4), (110, 1)]
            .into_iter()
            .map(|(referencing, referenced)| RawObjectDependency {
                referencing_object_id: referencing,
                referenced_object_id: referenced,
            })
            .collect();

        let pulled = assemble(&raw);

        assert_eq!(
            pulled.schema.tables.keys().collect::<Vec<_>>(),
            [&TableName::new("dbo", "plain")]
        );
        assert!(
            pulled.schema.tables[&TableName::new("dbo", "plain")]
                .foreign_keys
                .is_empty()
        );
        assert!(pulled.schema.modules.is_empty());
        for (name, kind) in [
            ("acct", "an updatable ledger table"),
            ("MSSQL_LedgerHistoryFor_1", "a ledger history table"),
            ("audit_log", "an append-only ledger table"),
            ("MSSQL_DroppedLedgerTable_gone_0A", "a dropped ledger table"),
        ] {
            assert!(
                pulled.limitations.iter().any(|l| {
                    l.target.object_name() == TableName::new("dbo", name) && l.detail.contains(kind)
                }),
                "{name}: {:?}",
                pulled.limitations
            );
        }
        assert!(pulled.limitations.iter().any(|l| {
            l.target.object_name() == TableName::new("dbo", "plain")
                && l.detail.contains("fk_plain_acct")
                && l.detail.contains("ledger table dbo.acct")
        }));
        assert_eq!(pulled.limitations.len(), 5, "{:?}", pulled.limitations);
        for name in [
            "acct_Ledger",
            "audit_log_Ledger",
            "MSSQL_DroppedLedgerView_gone_0B",
        ] {
            assert!(
                pulled.unmanaged_modules.iter().any(|module| {
                    module.target.object_name() == TableName::new("dbo", name)
                        && module.why.contains("ledger view")
                }),
                "{name}: {:?}",
                pulled.unmanaged_modules
            );
        }
        assert!(pulled.unmanaged_modules.iter().any(|module| {
            module.target.object_name() == TableName::new("dbo", "v_acct")
                && module.why.contains("create-time-bound dependency")
        }));
    }

    #[test]
    fn a_ledger_view_id_alone_does_not_omit_an_ordinary_table() {
        // `ledger_view_id` is read for the ledger tables only; an ordinary
        // table carrying one (it cannot, but the read must not care) stays.
        let mut raw = raw_one_table();
        raw.tables[0].ledger_view_id = Some(99);
        let pulled = assemble(&raw);
        assert!(
            pulled
                .schema
                .tables
                .contains_key(&TableName::new("dbo", "t"))
        );
        assert!(pulled.limitations.is_empty(), "{:?}", pulled.limitations);
    }

    /// ADR-0002: a module pbps can read becomes part of the desired state, and
    /// what it reads back is the *body* — the prefix is the emitter's, and
    /// keeping it would make every declaration compare unequal to the database
    /// it came from.
    #[test]
    fn readable_modules_become_part_of_the_schema() {
        let p = assemble(&catalog_with(vec![
            module(
                "dbo",
                "v_active",
                ModuleKind::View,
                Some("CREATE OR ALTER VIEW [dbo].[v_active]\nAS\nSELECT id FROM dbo.customer"),
            ),
            module(
                "dbo",
                "sp_reprice",
                ModuleKind::Procedure,
                Some(
                    "CREATE PROCEDURE dbo.sp_reprice @pct int AS UPDATE dbo.customer SET id = id;",
                ),
            ),
        ]));
        assert!(p.unmanaged_modules.is_empty(), "{:?}", p.unmanaged_modules);
        assert_eq!(p.schema.modules.len(), 2);
        assert_eq!(
            p.schema.modules[&"dbo.v_active".parse::<pbps_model::ModuleId>().unwrap()].definition,
            "SELECT id FROM dbo.customer"
        );
        assert_eq!(
            p.schema.modules[&"dbo.sp_reprice".parse::<pbps_model::ModuleId>().unwrap()].definition,
            "@pct int AS UPDATE dbo.customer SET id = id;"
        );
    }

    /// A trigger's table comes from the catalog, which knows it even when the
    /// definition text leaves it unqualified.
    #[test]
    fn a_trigger_keeps_the_table_it_is_on() {
        let mut trg = module(
            "dbo",
            "trg_audit",
            ModuleKind::Trigger,
            Some("CREATE TRIGGER dbo.trg_audit ON dbo.customer AFTER INSERT AS SELECT 1;"),
        );
        trg.parent = Some(("dbo".into(), "customer".into()));
        let p = assemble(&catalog_with(vec![trg]));
        // The table is in the key now, not in a field beside it
        // (ADR-0009 §1).
        let id: pbps_model::ModuleId = "dbo.customer.trg_audit".parse().unwrap();
        let m = &p.schema.modules[&id];
        assert_eq!(
            id.attached_to()
                .map(|name| name.raw().to_string())
                .as_deref(),
            Some("dbo.customer")
        );
        assert_eq!(m.definition, "AFTER INSERT AS SELECT 1;");
    }

    #[test]
    fn a_trigger_on_a_temporal_table_is_inventoried_with_its_parent() {
        let mut raw = raw_one_table();
        let mut plain = raw.tables[0].clone();
        plain.object_id = 2;
        plain.name = "plain".into();
        raw.tables.push(plain);
        let mut column = raw.columns[0].clone();
        column.object_id = 2;
        raw.columns.push(column);
        raw.tables[0].temporal_type = 2;
        for table in ["t", "plain"] {
            let mut trigger = module(
                "dbo",
                &format!("tr_{table}"),
                ModuleKind::Trigger,
                Some(&format!(
                    "CREATE TRIGGER dbo.tr_{table} ON dbo.{table} AFTER INSERT AS SELECT 1;"
                )),
            );
            trigger.parent = Some(("dbo".into(), table.into()));
            raw.modules.push(trigger);
        }
        let pulled = assemble(&raw);
        assert_eq!(pulled.schema.modules.len(), 1);
        assert!(
            pulled
                .schema
                .modules
                .contains_key(&"dbo.plain.tr_plain".parse().unwrap())
        );
        assert_eq!(pulled.unmanaged_modules.len(), 1);
        assert_eq!(
            pulled.unmanaged_modules[0].target.object_name(),
            TableName::new("dbo", "tr_t")
        );
        assert!(
            pulled.unmanaged_modules[0]
                .why
                .contains("system versioning")
        );
    }

    #[test]
    fn unavailable_dependency_closure_visits_each_edge_once() {
        use std::cell::Cell;

        let mut modules: Vec<_> = (2..=65)
            .rev()
            .map(|id| {
                let mut view = module("dbo", &format!("v_{id}"), ModuleKind::View, None);
                view.object_id = id;
                view
            })
            .collect();
        let mut deferred = module("dbo", "p_deferred", ModuleKind::Procedure, None);
        deferred.object_id = 100;
        let mut behind_deferred = module("dbo", "v_deferred", ModuleKind::View, None);
        behind_deferred.object_id = 101;
        modules.extend([deferred, behind_deferred]);
        let mut dependencies: Vec<_> = (2..=65)
            .rev()
            .map(|id| RawObjectDependency {
                referencing_object_id: id,
                referenced_object_id: id - 1,
            })
            .collect();
        // A reachable cycle still terminates. Deferred and unknown modules
        // cannot carry omission through to their dependents; an unseeded
        // cycle does not itself make an object unavailable.
        dependencies.extend([(2, 65), (100, 1), (101, 100), (200, 1), (101, 101)].map(
            |(referencing_object_id, referenced_object_id)| RawObjectDependency {
                referencing_object_id,
                referenced_object_id,
            },
        ));
        // Counts every read of an edge, not only its pull from the iterator:
        // an implementation that collected the edges once and rescanned them
        // pulls each once and reads each once per pass (#579).
        struct Observed<'a> {
            edge: &'a RawObjectDependency,
            reads: &'a Cell<usize>,
        }
        impl std::ops::Deref for Observed<'_> {
            type Target = RawObjectDependency;
            fn deref(&self) -> &RawObjectDependency {
                self.reads.set(self.reads.get() + 1);
                self.edge
            }
        }
        let visits: Vec<_> = dependencies.iter().map(|_| Cell::new(0)).collect();
        let reads: Vec<_> = dependencies.iter().map(|_| Cell::new(0)).collect();
        let mut unavailable = BTreeSet::from([1]);
        extend_unavailable_modules(
            &modules,
            dependencies.iter().enumerate().map(|(index, edge)| {
                visits[index].set(visits[index].get() + 1);
                Observed {
                    edge,
                    reads: &reads[index],
                }
            }),
            &mut unavailable,
        );

        assert_eq!(unavailable, (1..=65).collect());
        assert!(
            visits.iter().all(|count| count.get() == 1),
            "each catalog edge must be pulled once: {visits:?}"
        );
        assert!(
            reads.iter().all(|count| count.get() == 1),
            "each catalog edge must be read once: {reads:?}"
        );

        // The production shape, on the same input, reaches the same set.
        let mut unavailable = BTreeSet::from([1]);
        extend_unavailable_modules(&modules, &dependencies, &mut unavailable);
        assert_eq!(unavailable, (1..=65).collect());
    }

    #[test]
    fn create_time_bound_modules_follow_temporal_dependencies_transitively() {
        let mut raw = raw_one_table();
        raw.tables[0].temporal_type = 2;

        let mut direct = module(
            "dbo",
            "v_direct",
            ModuleKind::View,
            Some("CREATE VIEW dbo.v_direct AS SELECT id FROM dbo.t"),
        );
        direct.object_id = 10;
        let mut transitive = module(
            "dbo",
            "v_transitive",
            ModuleKind::View,
            Some("CREATE VIEW dbo.v_transitive AS SELECT id FROM dbo.v_direct"),
        );
        transitive.object_id = 11;
        let mut deferred = module(
            "dbo",
            "p_deferred",
            ModuleKind::Procedure,
            Some("CREATE PROCEDURE dbo.p_deferred AS SELECT id FROM dbo.t"),
        );
        deferred.object_id = 12;
        let mut trigger = module(
            "dbo",
            "tr_transitive",
            ModuleKind::Trigger,
            Some(
                "CREATE TRIGGER dbo.tr_transitive ON dbo.v_transitive INSTEAD OF INSERT AS SELECT 1",
            ),
        );
        trigger.object_id = 13;
        trigger.parent_object_id = Some(11);
        trigger.parent = Some(("dbo".into(), "v_transitive".into()));
        raw.modules = vec![direct, transitive, deferred, trigger];
        raw.object_dependencies = vec![
            RawObjectDependency {
                referencing_object_id: 10,
                referenced_object_id: 1,
            },
            RawObjectDependency {
                referencing_object_id: 11,
                referenced_object_id: 10,
            },
            RawObjectDependency {
                referencing_object_id: 12,
                referenced_object_id: 1,
            },
        ];

        let pulled = assemble(&raw);

        assert_eq!(pulled.schema.modules.len(), 1);
        assert!(
            pulled
                .schema
                .modules
                .contains_key(&"dbo.p_deferred".parse().unwrap())
        );
        for name in ["v_direct", "v_transitive"] {
            assert!(pulled.unmanaged_modules.iter().any(|module| {
                module.target.object_name() == TableName::new("dbo", name)
                    && module.why.contains("create-time-bound dependency")
            }));
        }
        assert!(pulled.unmanaged_modules.iter().any(|module| {
            module.target.object_name() == TableName::new("dbo", "tr_transitive")
                && module.why.contains("another omitted module")
        }));
    }

    #[test]
    fn a_check_calling_an_unavailable_function_is_inventoried() {
        let mut raw = raw_one_table();
        let mut plain = raw.tables[0].clone();
        plain.object_id = 2;
        plain.name = "plain".into();
        raw.tables.push(plain);
        let mut column = raw.columns[0].clone();
        column.object_id = 2;
        raw.columns.push(column);
        raw.tables[0].temporal_type = 2;

        let mut function = module(
            "dbo",
            "fn_temporal",
            ModuleKind::Function,
            Some(
                "CREATE FUNCTION dbo.fn_temporal() RETURNS int WITH SCHEMABINDING AS BEGIN RETURN (SELECT MAX(id) FROM dbo.t); END",
            ),
        );
        function.object_id = 10;
        function.requires_bound_references = true;
        raw.modules.push(function);
        raw.checks.push(RawCheck {
            is_disabled: false,
            is_not_trusted: false,
            is_not_for_replication: false,
            object_id: 2,
            constraint_object_id: 20,
            name: "ck_plain_temporal_fn".into(),
            definition: "(dbo.fn_temporal()>=(0))".into(),
        });
        raw.object_dependencies = vec![
            RawObjectDependency {
                referencing_object_id: 10,
                referenced_object_id: 1,
            },
            RawObjectDependency {
                referencing_object_id: 20,
                referenced_object_id: 10,
            },
        ];

        let pulled = assemble(&raw);

        assert!(
            pulled.schema.tables[&TableName::new("dbo", "plain")]
                .checks
                .is_empty()
        );
        assert!(pulled.limitations.iter().any(|limitation| {
            limitation.target.object_name() == TableName::new("dbo", "plain")
                && limitation.detail.contains("ck_plain_temporal_fn")
                && limitation
                    .detail
                    .contains("omitted temporal, ledger, partitioned or unreadable-placement object or module")
        }));
    }

    #[test]
    fn a_default_calling_an_unavailable_function_is_inventoried() {
        let mut raw = raw_one_table();
        let mut plain = raw.tables[0].clone();
        plain.object_id = 2;
        plain.name = "plain".into();
        raw.tables.push(plain);
        let mut column = raw.columns[0].clone();
        column.object_id = 2;
        column.default = Some("(dbo.fn_temporal())".into());
        column.default_constraint = Some((20, "df_plain_temporal_fn".into()));
        raw.columns.push(column);
        raw.tables[0].temporal_type = 2;

        let mut function = module(
            "dbo",
            "fn_temporal",
            ModuleKind::Function,
            Some(
                "CREATE FUNCTION dbo.fn_temporal() RETURNS int WITH SCHEMABINDING AS BEGIN RETURN (SELECT MAX(id) FROM dbo.t); END",
            ),
        );
        function.object_id = 10;
        function.requires_bound_references = true;
        raw.modules.push(function);
        raw.object_dependencies = vec![
            RawObjectDependency {
                referencing_object_id: 10,
                referenced_object_id: 1,
            },
            RawObjectDependency {
                referencing_object_id: 20,
                referenced_object_id: 10,
            },
        ];

        let pulled = assemble(&raw);

        assert_eq!(
            pulled.schema.tables[&TableName::new("dbo", "plain")].columns["id"].value_source,
            pbps_model::ValueSource::None
        );
        assert!(pulled.limitations.iter().any(|limitation| {
            limitation.target.object_name() == TableName::new("dbo", "plain")
                && limitation.detail.contains("df_plain_temporal_fn")
                && limitation
                    .detail
                    .contains("omitted temporal, ledger, partitioned or unreadable-placement object or module")
        }));
    }

    /// A module whose definition cannot be read, or whose shape the emitter
    /// could not reproduce, is inventoried with the reason — never dropped in
    /// silence, which would leave the next plan proposing its destruction.
    #[test]
    fn unmanageable_modules_are_inventoried_with_the_reason() {
        let mut clr = module("dbo", "sp_clr", ModuleKind::Procedure, None);
        clr.clr = true;
        let p = assemble(&catalog_with(vec![
            // Encrypted, or hidden from this login: no definition at all.
            module("dbo", "sp_secret", ModuleKind::Procedure, None),
            clr,
            // An option the model cannot hold, beside the one it can.
            // Recreating the view without it would silently remove it.
            module(
                "dbo",
                "v_bound",
                ModuleKind::View,
                Some("CREATE VIEW dbo.v_bound WITH SCHEMABINDING, VIEW_METADATA AS SELECT 1"),
            ),
            module(
                "dbo",
                "v_meta",
                ModuleKind::View,
                Some("CREATE VIEW dbo.v_meta WITH VIEW_METADATA AS SELECT 1"),
            ),
        ]));
        assert!(p.schema.modules.is_empty());
        let why = |name: &str| {
            p.unmanaged_modules
                .iter()
                .find(|u| u.target.object_name().name == name)
                .unwrap_or_else(|| panic!("{name} not inventoried: {:?}", p.unmanaged_modules))
                .why
                .clone()
        };
        assert_eq!(p.unmanaged_modules.len(), 4);
        assert!(
            why("sp_secret").contains("ENCRYPTION"),
            "{}",
            why("sp_secret")
        );
        assert!(why("sp_clr").contains("CLR"), "{}", why("sp_clr"));
        assert!(!why("sp_secret").contains("CLR"));
        assert!(
            why("v_bound").contains("schema-bound"),
            "{}",
            why("v_bound")
        );
        assert!(why("v_bound").contains("VIEW_METADATA"));
        assert!(!why("v_meta").contains("schema-bound"), "{}", why("v_meta"));
    }

    fn view_index(
        object_id: i32,
        name: &str,
        column: &str,
        kind: IndexKind,
        flags: (bool, bool, bool),
    ) -> RawIndexColumn {
        let (unique, included, disabled) = flags;
        RawIndexColumn {
            is_disabled: disabled,
            ignore_dup_key: false,
            object_id,
            index_name: name.into(),
            is_unique: unique,
            kind,
            filter: None,
            column: column.into(),
            is_included: included,
            is_descending: false,
            placement: Placement::Filegroup,
            filegroup: None,
        }
    }

    /// An indexed view keeps its indexes and which is clustered, so the next
    /// alter can restate them (`CREATE OR ALTER VIEW` drops them all). DEC-2329.3.
    #[test]
    fn an_indexed_view_is_managed_with_its_indexes() {
        let mut raw = catalog_with(vec![module(
            "dbo",
            "v",
            ModuleKind::View,
            Some("CREATE VIEW dbo.v WITH SCHEMABINDING AS SELECT id, a, b FROM dbo.t"),
        )]);
        let on = raw.modules[0].object_id;
        raw.index_columns = vec![
            view_index(
                on,
                "ix_a",
                "a",
                IndexKind::Nonclustered,
                (false, false, false),
            ),
            view_index(
                on,
                "ix_a",
                "b",
                IndexKind::Nonclustered,
                (false, true, false),
            ),
            view_index(on, "ux_v", "id", IndexKind::Clustered, (true, false, false)),
        ];
        let p = assemble(&raw);
        assert!(p.unmanaged_modules.is_empty(), "{:?}", p.unmanaged_modules);
        let options = &p.schema.modules.values().next().unwrap().options;
        assert_eq!(options.clustered.as_ref().map(|c| c.raw()), Some("ux_v"));
        assert_eq!(options.indexes.len(), 2);
        let ix = &options.indexes[&pbps_model::ObjectLocalName::from("ix_a")];
        assert_eq!(ix.include, ["b".into()]);
        assert!(!ix.unique);
        assert!(options.indexes[&pbps_model::ObjectLocalName::from("ux_v")].unique);
    }

    /// An index of an indexed view on a filegroup other than the default is
    /// declared and drawn into ONE notice for the view, as a table's are
    /// (DEC-1227.1). A view on the default draws none, and neither does a view
    /// that is not declared.
    #[test]
    fn an_indexed_view_on_an_off_default_filegroup_is_noticed_once() {
        let view = |name: &str, id: i32, definition: &str| {
            let mut m = module("dbo", name, ModuleKind::View, Some(definition));
            m.object_id = id;
            m
        };
        let mut raw = catalog_with(vec![
            view(
                "v_off",
                100,
                "CREATE VIEW dbo.v_off WITH SCHEMABINDING AS SELECT id, a, b FROM dbo.t",
            ),
            view(
                "v_on",
                101,
                "CREATE VIEW dbo.v_on WITH SCHEMABINDING AS SELECT id, a FROM dbo.t",
            ),
        ]);
        let mut clustered = view_index(
            100,
            "ux_off",
            "id",
            IndexKind::Clustered,
            (true, false, false),
        );
        clustered.placement = Placement::OffDefaultFilegroup;
        let mut second = view_index(
            100,
            "ix_off",
            "a",
            IndexKind::Nonclustered,
            (false, false, false),
        );
        second.placement = Placement::OffDefaultFilegroup;
        let mut second_column = view_index(
            100,
            "ix_off",
            "b",
            IndexKind::Nonclustered,
            (false, false, false),
        );
        second_column.placement = Placement::OffDefaultFilegroup;
        raw.index_columns = vec![
            clustered,
            second,
            second_column,
            view_index(
                100,
                "ix_plain",
                "b",
                IndexKind::Nonclustered,
                (false, false, false),
            ),
            view_index(
                101,
                "ux_on",
                "id",
                IndexKind::Clustered,
                (true, false, false),
            ),
        ];
        let p = assemble(&raw);
        assert!(p.unmanaged_modules.is_empty(), "{:?}", p.unmanaged_modules);
        assert_eq!(p.schema.modules.len(), 2);
        assert!(p.limitations.is_empty(), "{:?}", p.limitations);
        assert_eq!(
            p.catalog_notices,
            [
                "dbo.v_off: index `ix_off`, index `ux_off` sit on a filegroup other than the \
              database's default; the declarations do not hold a filegroup, so a bootstrap \
              places them on the target's default filegroup"
            ]
        );

        // Negative: a view that is not declared (its index is filtered, which
        // a declaration cannot hold) draws no notice for the index it lost.
        let mut raw = catalog_with(vec![view(
            "v_lost",
            100,
            "CREATE VIEW dbo.v_lost WITH SCHEMABINDING AS SELECT id, a FROM dbo.t",
        )]);
        let mut lost = view_index(100, "ux", "id", IndexKind::Clustered, (true, false, false));
        lost.placement = Placement::OffDefaultFilegroup;
        let mut filtered = view_index(
            100,
            "ix",
            "a",
            IndexKind::Nonclustered,
            (false, false, false),
        );
        filtered.filter = Some("a > 0".to_owned());
        raw.index_columns = vec![lost, filtered];
        let p = assemble(&raw);
        assert!(p.schema.modules.is_empty(), "{:?}", p.schema.modules.keys());
        assert!(p.catalog_notices.is_empty(), "{:?}", p.catalog_notices);
    }

    /// An index the model cannot hold keeps the whole view unmanaged: managing
    /// the view without it would drop it on the next restatement.
    #[test]
    fn a_view_with_an_index_the_model_cannot_hold_is_inventoried() {
        for (kind, flags, filter, why) in [
            (
                IndexKind::Nonclustered,
                (false, false, true),
                None,
                "disabled",
            ),
            (
                IndexKind::Nonclustered,
                (false, false, false),
                Some("a > 0"),
                "filtered",
            ),
            (
                IndexKind::Unmodelled(6),
                (false, false, false),
                None,
                "columnstore",
            ),
        ] {
            let mut raw = catalog_with(vec![module(
                "dbo",
                "v",
                ModuleKind::View,
                Some("CREATE VIEW dbo.v WITH SCHEMABINDING AS SELECT id, a FROM dbo.t"),
            )]);
            let on = raw.modules[0].object_id;
            let mut column = view_index(on, "ix", "a", kind, flags);
            column.filter = filter.map(str::to_owned);
            raw.index_columns = vec![
                view_index(on, "ux_v", "id", IndexKind::Clustered, (true, false, false)),
                column,
            ];
            let p = assemble(&raw);
            assert!(p.schema.modules.is_empty(), "{why}");
            assert_eq!(p.unmanaged_modules.len(), 1, "{why}");
            assert!(
                p.unmanaged_modules[0].why.contains(why)
                    && p.unmanaged_modules[0].why.contains("`ix`"),
                "{why}: {:?}",
                p.unmanaged_modules
            );
        }
    }

    /// A schema-bound view is managed, and the flag is read from its header
    /// and cross-checked against the catalog (DEC-2329.1).
    #[test]
    fn a_schema_bound_view_is_managed_with_its_flag() {
        let p = assemble(&catalog_with(vec![
            module(
                "dbo",
                "v_bound",
                ModuleKind::View,
                Some("CREATE VIEW dbo.v_bound WITH SCHEMABINDING AS SELECT id FROM dbo.t"),
            ),
            module(
                "dbo",
                "v_plain",
                ModuleKind::View,
                Some("CREATE VIEW dbo.v_plain AS SELECT id FROM dbo.t"),
            ),
        ]));
        assert!(p.unmanaged_modules.is_empty(), "{:?}", p.unmanaged_modules);
        let by_name = |name: &str| {
            p.schema
                .modules
                .iter()
                .find(|(id, _)| id.name() == name)
                .map(|(_, m)| m)
                .unwrap_or_else(|| panic!("{name} missing"))
        };
        assert!(by_name("v_bound").options.schemabinding);
        assert_eq!(by_name("v_bound").definition, "SELECT id FROM dbo.t");
        assert!(!by_name("v_plain").options.schemabinding);
    }

    /// The header and the catalog must agree before a view is managed: a flag
    /// taken from the wrong one would recreate the view wrongly.
    #[test]
    fn a_view_whose_header_and_catalog_disagree_about_schemabinding_is_inventoried() {
        let mut lying = module(
            "dbo",
            "v_lying",
            ModuleKind::View,
            Some("CREATE VIEW dbo.v_lying WITH SCHEMABINDING AS SELECT 1"),
        );
        lying.schema_bound = false;
        let p = assemble(&catalog_with(vec![lying]));
        assert!(p.schema.modules.is_empty());
        assert_eq!(p.unmanaged_modules.len(), 1);
        assert!(p.unmanaged_modules[0].why.contains("disagree"));
    }

    /// A quoted identifier may hold the punctuation the id's string form uses
    /// for structure. Written to a snapshot such a module would read back as
    /// another one — `dbo.audit.v1` as a trigger on `dbo.audit`, `dbo.sales(archive)`
    /// as a routine — so it is inventoried instead, with the reason.
    #[test]
    fn a_module_whose_name_the_id_cannot_spell_is_inventoried() {
        let p = assemble(&catalog_with(vec![
            module(
                "dbo",
                "audit.v1",
                ModuleKind::View,
                Some("CREATE VIEW dbo.[audit.v1] AS SELECT 1"),
            ),
            module(
                "dbo",
                "sales(archive)",
                ModuleKind::View,
                Some("CREATE VIEW dbo.[sales(archive)] AS SELECT 1"),
            ),
            module(
                "dbo",
                "sales_archive",
                ModuleKind::View,
                Some("CREATE VIEW dbo.[sales_archive] AS SELECT 1"),
            ),
        ]));
        assert_eq!(
            p.schema
                .modules
                .keys()
                .map(|id| id.raw().to_string())
                .collect::<Vec<_>>(),
            ["dbo.sales_archive"],
            "{:?}",
            p.unmanaged_modules
        );
        assert_eq!(p.unmanaged_modules.len(), 2, "{:?}", p.unmanaged_modules);
        for u in &p.unmanaged_modules {
            assert!(u.why.contains("period or a parenthesis"), "{u:?}");
        }
    }

    /// SQL Server persists QUOTED_IDENTIFIER and ANSI_NULLS with the module and
    /// re-applies them on every execution, so a module created with either OFF
    /// does not mean the same thing as the identical text recreated by pbps.
    /// The model has nowhere to keep them, so the honest answer is an inventory
    /// entry rather than a claim that it round-trips.
    #[test]
    fn a_module_with_nondefault_set_options_is_inventoried() {
        let mut m = module(
            "dbo",
            "v_quirk",
            ModuleKind::View,
            Some("CREATE VIEW dbo.v_quirk AS SELECT 1"),
        );
        m.default_set_options = false;
        let p = assemble(&catalog_with(vec![m]));
        assert!(p.schema.modules.is_empty());
        assert_eq!(p.unmanaged_modules.len(), 1);
        assert!(
            p.unmanaged_modules[0].why.contains("QUOTED_IDENTIFIER"),
            "{:?}",
            p.unmanaged_modules
        );
    }

    #[test]
    fn a_database_with_no_modules_reports_an_empty_inventory() {
        let p = assemble(&raw_one_table());
        assert!(p.unmanaged_modules.is_empty());
        assert!(p.schema.modules.is_empty());
    }

    /// The order must not depend on what the server happened to return.
    #[test]
    fn the_inventory_is_sorted_and_deduplicated() {
        let p = assemble(&catalog_with(vec![
            module("dbo", "zzz", ModuleKind::View, None),
            module("app", "aaa", ModuleKind::Trigger, None),
            module("dbo", "zzz", ModuleKind::View, None),
        ]));
        assert_eq!(
            p.unmanaged_modules
                .iter()
                .map(|m| m.target.to_string())
                .collect::<Vec<_>>(),
            ["app.aaa".to_owned(), "dbo.zzz".to_owned()]
        );
    }

    #[test]
    fn an_unreadable_module_keeps_a_dotted_identifier_structured() {
        let p = assemble(&catalog_with(vec![module(
            "dbo",
            "audit.v1",
            ModuleKind::Procedure,
            None,
        )]));
        assert_eq!(p.unmanaged_modules.len(), 1);
        assert_eq!(
            p.unmanaged_modules[0].target.object_name(),
            ObjectName::new("dbo", "audit.v1")
        );
    }

    #[test]
    fn every_module_type_code_maps_to_the_right_word() {
        for (code, want) in [
            ("V", Some("view")),
            ("P", Some("procedure")),
            ("PC", Some("procedure")),
            ("FN", Some("function")),
            ("IF", Some("function")),
            ("TF", Some("function")),
            ("TR", Some("trigger")),
        ] {
            assert_eq!(
                kind_from_type_code(code).map(ModuleKind::as_str),
                want,
                "type code {code}"
            );
        }
        // A table is not a module, and neither is a constraint; mislabelling one
        // would put it in the inventory as something the user must act on.
        assert_eq!(kind_from_type_code("U"), None);
        assert_eq!(kind_from_type_code("PK"), None);
        assert_eq!(kind_from_type_code("D"), None);
    }

    // ---- splitting a stored definition (ADR-0002) ----

    /// The round trip that matters: what the emitter writes, the splitter has
    /// to give back. Anything else and every apply would be followed by drift.
    #[test]
    fn what_the_emitter_writes_splits_back_into_the_body() {
        let name: ObjectName = "dbo.active_customer".parse().unwrap();
        for (kind, on, body) in [
            (
                ModuleKind::View,
                None,
                "SELECT customer_id\nFROM dbo.customer",
            ),
            (ModuleKind::Procedure, None, "@since date\nAS\nSELECT 1;"),
            (
                ModuleKind::Function,
                None,
                "(@a int)\nRETURNS int\nAS\nBEGIN RETURN @a; END",
            ),
            (
                ModuleKind::Trigger,
                Some("dbo.customer"),
                "AFTER INSERT\nAS SELECT 1;",
            ),
        ] {
            let module = Module {
                kind,
                description: None,
                definition: body.to_owned(),
                options: Default::default(),
            };
            let on: Option<ObjectName> = on.map(|t| t.parse().unwrap());
            let id = match &on {
                Some(table) => pbps_model::ModuleId::Trigger {
                    on: table.clone(),
                    name: name.name.clone(),
                },
                None => pbps_model::ModuleId::Named(name.clone()),
            };
            let stored = crate::emit::module_definition(&id, &module).expect("emit");
            let (back_on, back_body, back_bound) = split_module(kind, &stored, false)
                .unwrap_or_else(|| panic!("could not split:\n{stored}"));
            assert_eq!(back_body, body, "{kind}");
            assert_eq!(back_on, on, "{kind}");
            assert!(!back_bound, "{kind}");
        }
    }

    /// The option sits between the name and the `AS`, written by the emitter
    /// and read back by the splitter, in whatever case and spacing a person
    /// puts it (DEC-2329.1).
    #[test]
    fn a_views_schemabinding_round_trips_through_the_emitter_and_the_splitter() {
        let id = pbps_model::ModuleId::Named(ObjectName::new("dbo".to_owned(), "v".to_owned()));
        for bound in [true, false] {
            let module = Module {
                kind: ModuleKind::View,
                description: None,
                definition: "SELECT id FROM dbo.t".to_owned(),
                options: pbps_model::ModuleOptions {
                    schemabinding: bound,
                    ..Default::default()
                },
            };
            let stored = crate::emit::module_definition(&id, &module).expect("emit");
            assert_eq!(stored.contains("WITH SCHEMABINDING"), bound, "{stored}");
            let (_, body, back) = split_module(ModuleKind::View, &stored, false)
                .unwrap_or_else(|| panic!("could not split:\n{stored}"));
            assert_eq!((body.as_str(), back), ("SELECT id FROM dbo.t", bound));
        }
        for stored in [
            "create view dbo.v with schemabinding as select 1",
            "CREATE VIEW dbo.v\n  WITH\n  SCHEMABINDING\nAS select 1",
            "CREATE VIEW dbo.v /* bound */ WITH SCHEMABINDING -- why\nAS select 1",
        ] {
            let (_, body, bound) = split_module(ModuleKind::View, stored, false)
                .unwrap_or_else(|| panic!("could not split: {stored}"));
            assert!(bound, "{stored}");
            assert_eq!(body.to_lowercase(), "select 1", "{stored}");
        }
        // The word in a place that is not the header says nothing: a column
        // alias, or a comment inside the query.
        let (_, _, bound) = split_module(
            ModuleKind::View,
            "CREATE VIEW dbo.v AS SELECT 1 AS schemabinding -- WITH SCHEMABINDING",
            false,
        )
        .unwrap();
        assert!(!bound);
    }

    /// A hand-written module was not written by the emitter, and the shapes it
    /// takes are the whole reason the splitter is tolerant.
    #[test]
    fn hand_written_spellings_still_split() {
        for stored in [
            "create view dbo.v as select 1",
            "CREATE   VIEW   [dbo] . [v]\n  AS  select 1",
            "-- who and why\nCREATE VIEW dbo.v\nAS select 1",
            "/* header */ CREATE OR ALTER VIEW dbo.v AS select 1",
        ] {
            let split = split_module(ModuleKind::View, stored, false);
            assert!(split.is_some(), "{stored}");
            assert!(
                split.unwrap().1.to_lowercase().contains("select 1"),
                "{stored}"
            );
        }
        // `PROC` is a legal abbreviation, and a definition using it is not a
        // module pbps should refuse to manage.
        assert!(
            split_module(
                ModuleKind::Procedure,
                "CREATE PROC dbo.p AS SELECT 1",
                false
            )
            .is_some()
        );

        // The ANSI spelling of a quoted name means the same thing as brackets
        // under QUOTED_IDENTIFIER ON, which is the only setting pbps manages.
        let split = split_module(
            ModuleKind::View,
            "CREATE VIEW \"dbo\".\"active customer\" AS SELECT 1",
            false,
        );
        assert_eq!(
            split,
            Some((None, "SELECT 1".to_owned(), false)),
            "ANSI quoting"
        );
        // Including its doubled-quote escape.
        assert!(
            split_module(
                ModuleKind::View,
                "CREATE VIEW \"dbo\".\"say \"\"hi\"\"\" AS SELECT 1",
                false
            )
            .is_some()
        );

        // An unqualified trigger target is the commonest spelling of all, and
        // the catalog knows the schema even though the text does not. The split
        // leaves `on` empty for `assemble` to fill from `sys.objects`.
        let split = split_module(
            ModuleKind::Trigger,
            "CREATE TRIGGER dbo.trg ON customer AFTER INSERT AS SELECT 1",
            true,
        );
        assert_eq!(
            split,
            Some((None, "AFTER INSERT AS SELECT 1".to_owned(), false))
        );
    }

    /// A comment in the header is skipped as one however it is terminated and
    /// however deeply it nests: what follows it is the definition, and reading
    /// any of it as comment — or any of the comment as definition — reports a
    /// readable module as one this tool cannot read.
    #[test]
    fn a_header_comment_ends_where_the_engine_ends_it() {
        let plain = split_module(ModuleKind::View, "CREATE VIEW dbo.v AS SELECT 1", false);
        assert_eq!(plain, Some((None, "SELECT 1".to_owned(), false)));
        for stored in [
            // A carriage return ends a line comment here, so the `AS` after it
            // is code. Ending the comment at `\n` alone took the whole rest of
            // the definition with it.
            "CREATE VIEW dbo.v -- note\rAS SELECT 1",
            "CREATE VIEW dbo.v -- note\r\nAS SELECT 1",
            "CREATE VIEW dbo.v -- note\nAS SELECT 1",
            // Block comments nest: the outer one ends at its own terminator.
            // Ending at the first `*/` left ` c */ AS SELECT 1` to be read as
            // code, where the keyword scan meets `c` and refuses.
            "CREATE VIEW dbo.v /* a /* b */ c */ AS SELECT 1",
            "CREATE VIEW dbo.v /* a /* b /* c */ d */ e */ AS SELECT 1",
            // The opener's own `*` must not also close it.
            "CREATE VIEW dbo.v /*/ still inside */ AS SELECT 1",
            // A line comment inside a block comment is comment, not a line
            // ending that could end the block.
            "CREATE VIEW dbo.v /* -- a */ AS SELECT 1",
        ] {
            assert_eq!(
                split_module(ModuleKind::View, stored, false),
                plain,
                "{stored:?}"
            );
        }
        // And the trigger target is read from the definition, not from an `ON`
        // that a nested comment holds.
        assert_eq!(
            split_module(
                ModuleKind::Trigger,
                "CREATE TRIGGER dbo.trg /* /* ON wrong */ */ ON dbo.customer AFTER INSERT AS SELECT 1",
                false,
            ),
            Some((
                Some(TableName::new("dbo".to_owned(), "customer".to_owned())),
                "AFTER INSERT AS SELECT 1".to_owned(),
                false
            ))
        );
    }

    /// When the scan meets something it cannot account for it must return
    /// nothing rather than guess: a wrong split would silently drop part of the
    /// definition, and the next apply would recreate the object without it.
    #[test]
    fn an_unaccountable_definition_does_not_split() {
        for stored in [
            // Another option, alone or beside the one pbps holds: recreating
            // the view without it would change what the view does.
            "CREATE VIEW dbo.v WITH VIEW_METADATA AS SELECT 1",
            "CREATE VIEW dbo.v WITH SCHEMABINDING, VIEW_METADATA AS SELECT 1",
            "CREATE VIEW dbo.v WITH ENCRYPTION AS SELECT 1",
            "CREATE VIEW dbo.v WITH SCHEMABINDING SELECT 1",
            // Unqualified, and this time the catalog has no parent to fall back
            // on: guessing a schema would attach the trigger to the wrong table.
            "CREATE TRIGGER trg ON customer AFTER INSERT AS SELECT 1",
            "ALTER VIEW dbo.v AS SELECT 1",
            // An unterminated block comment swallows the definition on the
            // server too. Reading past it would be guessing which half of the
            // text the engine took as comment.
            "CREATE VIEW dbo.v /* unterminated AS SELECT 1",
            // And nesting does not rescue it: the inner `*/` closes the inner
            // comment, leaving the outer one open to the end.
            "CREATE VIEW dbo.v /* a /* b */ AS SELECT 1",
            "",
        ] {
            let kind = if stored.contains("TRIGGER") {
                ModuleKind::Trigger
            } else {
                ModuleKind::View
            };
            assert!(split_module(kind, stored, false).is_none(), "{stored}");
        }
    }
}
