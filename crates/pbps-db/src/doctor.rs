//! What `doctor` asks a database about the connected account's permissions,
//! on every engine, and about the runway of its RANGE-partitioned tables.
//!
//! The question is read off the declarations, which is all `doctor` can see —
//! it never looks at a plan — and the reading is engine-free: which tables
//! declare rows and what their rows could do, which objects the managed roles
//! are granted on. What the engine answers, and how it is asked, is each
//! engine's (`pbps_mssql::doctor`, `pbps_pg::doctor`): a SQL Server
//! permission is held on `OBJECT::`, `SCHEMA::` or the database, a PostgreSQL
//! one is ownership or a privilege on a relation, and the two reports render
//! their securables in their own `GRANT` spelling. So the *ask* lives here and
//! the *held* stays with the engine (DECISIONS 417).

use pbps_model::ColumnName;
use std::collections::{BTreeMap, BTreeSet};

use pbps_model::{GrantTarget, ModuleId, ObjectName, Permission, Table};

/// Everything the declarations say the deployment will need rights on.
///
/// One value rather than five parameters travelling together: they are
/// derived from the same load and handed on unchanged to every environment.
/// An engine reads the fields its permission model answers and documents the
/// ones it does not.
#[derive(Debug, Clone, Copy)]
pub struct Ask<'a> {
    /// The schemas this project manages.
    pub managed_schemas: &'a [String],
    /// Every table the declarations hold, under the managed schemas.
    pub managed_tables: &'a [ObjectName],
    /// Foreign-key targets the declarations do not hold.
    ///
    /// Membership of the managed *tables*, not of their schemas: an undeclared
    /// parent sharing a schema with the declarations is still somebody else's
    /// table, and neither engine's managed-table question reaches it
    /// (DECISIONS 509).
    pub referenced: &'a [ObjectName],
    /// The columns a declared key names on each of `referenced`'s targets —
    /// the union across every key that points there.
    ///
    /// Both engines grant `SELECT` and `REFERENCES` per column (issues #195
    /// and #215). A key and its preflight probe need only the columns it
    /// names; the target's unrelated columns must not demand wider grants.
    pub referenced_columns: &'a ReferencedColumns,
    /// What the managed roles are granted on (ADR-0005).
    pub granted: &'a GrantTargets,
    /// The tables that declare rows, and what each demands (ADR-0004).
    pub data: &'a DataTables,
    /// Every declared foreign key, by the table that holds it.
    ///
    /// The whole map, targets the declarations hold and targets they do not
    /// alike — [`Ask::referenced`] is the second half of it, kept apart
    /// because the two are asked about at different securables.
    ///
    /// This is how `doctor` reads a key the next apply takes away: the catalog
    /// has a key this map does not name, so a `DropForeignKey` runs before the
    /// deletes and the demands that key would have carried are not made
    /// (DECISIONS 513). Where the environment's recorded state lets the
    /// differ answer, a declared key the plan drops and *re-adds* is left out
    /// too, since it is just as absent while the deletes run (DEC-678.1). That
    /// includes an unchanged key rebuilt around a column the plan retypes
    /// (DEC-1511.1).
    pub declared_keys: &'a DeclaredKeys,
}

/// A foreign-key target the declarations do not hold, mapped to the columns a
/// declared key names on it — the union across every key that points there.
/// See [`Ask::referenced_columns`].
pub type ReferencedColumns = BTreeMap<ObjectName, BTreeSet<pbps_model::ColumnName>>;

/// The declared table holding foreign keys, mapped to the tables its keys
/// point at. See [`Ask::declared_keys`].
pub type DeclaredKeys = BTreeMap<ObjectName, BTreeSet<ObjectName>>;

/// What the managed roles are granted on, as `doctor` has to ask about it
/// (ADR-0005). Empty from the project files is not yet "no role": the
/// recorded state of the environment is consulted too, and a role it holds
/// that the declarations no longer have is one the next plan drops.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GrantTargets {
    /// Exact targets and privileges: PostgreSQL grant authority is per
    /// privilege, and a routine's signature distinguishes its overloads.
    /// The flat lists below remain the SQL Server securable-level demand.
    pub permissions: BTreeMap<GrantTarget, BTreeSet<Permission>>,
    /// The objects the declarations grant on, as two parts. Joined by the
    /// engine in its own spelling: a name holding a `.` or a `]` joined here
    /// would resolve to nothing and read as a gap the account did not have.
    pub objects: Vec<ObjectName>,
    pub schemas: Vec<String>,
    /// The managed roles by name, as the project files know them: declared,
    /// or recorded in the ids file. The roles in the environment's recorded
    /// state join them. Whatever all of these hold — in the recorded state,
    /// and in the catalog where this login can see it — is asked about too,
    /// because a grant that is gone from the declarations is a `REVOKE` the
    /// plan will write, and the securable it names is where the right to
    /// revoke has to be held; the declarations alone cannot see it.
    pub roles: Vec<pbps_model::RoleName>,
    /// Declared and ids-recorded tables whose adopted ACLs the plan manages.
    /// PostgreSQL adds the environment's recorded tables before inspecting ACLs.
    pub managed_tables: BTreeSet<ObjectName>,
    /// Declared module identities, including exact routine overloads. Recorded
    /// modules join these at the connected boundary, as in the differ's scope.
    pub managed_modules: BTreeSet<ModuleId>,
}

/// What one table's declaration could have done to its rows (ADR-0004).
///
/// Read off the declaration, which is all `doctor` can see — it never looks at
/// a plan. Each of the three is asked for on its own, because a declaration
/// can reach one and not another: an enumeration table whose only column is
/// its code inserts and deletes and can never update, and `mode: exact` with
/// no declared row deletes and can never insert.
///
/// Built only through [`DataDemand::of`], which answers `None` for a
/// declaration that could emit nothing at all — so "declares rows and demands
/// nothing" is an absence from [`DataTables`] rather than a value in it, and
/// the reading of the model happens in one place rather than at each caller.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataDemand {
    inserts: bool,
    corrects: bool,
    removes: bool,
    /// The columns an emitted `UPDATE` could name, in declaration order.
    ///
    /// Carried rather than recomputed because it is two answers, not one:
    /// whether the declaration can correct a row at all (`corrects` is this
    /// list being non-empty), and *which* columns the permission has to cover
    /// — the question a column-level grant makes different from the
    /// object-level one.
    row_columns: Vec<ColumnName>,
    /// The key and writable cells used by data readback.
    data_columns: Vec<ColumnName>,
    /// The key and cells explicitly supplied by at least one declared row.
    insert_columns: Vec<ColumnName>,
}

impl DataDemand {
    /// What this table's `data:` block could do to it, or `None` if nothing.
    ///
    /// `None` covers three cases that are all "no statement": no block at all,
    /// `mode: ensure` with no declared row — which manages no row, so it can
    /// neither insert nor correct nor remove — and a block whose table has no
    /// single-column primary key, which the differ refuses outright
    /// (`DataWithoutKey`). The last is a broken declaration rather than an
    /// empty one, and it is not read as good news anywhere: `validate` reports
    /// it, and `doctor` runs `validate`'s own findings beside this.
    #[must_use]
    pub fn of(table: &Table) -> Option<Self> {
        let data = table.data.as_ref()?;
        let key_column = table.data_key_column()?;
        let declares_a_row = !data.rows.is_empty();
        let row_columns: Vec<ColumnName> = table
            .row_columns(key_column.raw())
            .map(|(name, _)| name.clone())
            .collect();
        let demand = Self {
            insert_columns: std::iter::once(key_column.to_owned())
                .chain(
                    row_columns
                        .iter()
                        .filter(|name| data.rows.values().any(|row| row.0.contains_key(*name)))
                        .cloned(),
                )
                .collect(),
            data_columns: std::iter::once(key_column.to_owned())
                .chain(row_columns.iter().cloned())
                .collect(),
            inserts: declares_a_row,
            // Both halves are needed: a row to compare, and a cell to compare
            // it in. The differ builds an `UPDATE` only from `row_columns` and
            // emits it only if that came out non-empty.
            corrects: declares_a_row && !row_columns.is_empty(),
            // `exact` alone, whether or not a row is declared: with none, the
            // declaration says the table must be empty, and every surviving
            // row is a `DELETE`.
            removes: data.mode == pbps_model::DataMode::Exact,
            row_columns,
        };
        (demand.inserts || demand.corrects || demand.removes).then_some(demand)
    }

    /// Whether a row could be inserted, which is what `INSERT` is asked for.
    #[must_use]
    pub const fn inserts(&self) -> bool {
        self.inserts
    }

    /// Whether a row could be corrected, which is what `UPDATE` is asked for.
    #[must_use]
    pub const fn corrects(&self) -> bool {
        self.corrects
    }

    /// Whether a row could be removed, which is what `DELETE` is asked for.
    #[must_use]
    pub const fn removes(&self) -> bool {
        self.removes
    }

    /// The columns an emitted `UPDATE` could name — the set `UPDATE` has to
    /// be held on, column by column, when it is not held on the table.
    #[must_use]
    pub fn row_columns(&self) -> &[ColumnName] {
        &self.row_columns
    }

    /// Columns named by data readback, including omitted defaulted cells.
    #[must_use]
    pub fn data_columns(&self) -> &[ColumnName] {
        &self.data_columns
    }

    /// Columns an INSERT can explicitly name; omitted cells use their defaults.
    #[must_use]
    pub fn insert_columns(&self) -> &[ColumnName] {
        &self.insert_columns
    }
}

/// The tables whose declarations carry rows, and what each of them demands.
///
/// Keyed by the table, not by its schema: both engines authorize DML on the
/// table, and a grant a careful DBA puts there is invisible to a schema-scoped
/// question.
pub type DataTables = BTreeMap<ObjectName, DataDemand>;

#[cfg(test)]
mod tests {
    use super::*;
    use pbps_model::{Column, DataMode, PrimaryKey, Row, TableData, Value};

    #[test]
    fn insert_demand_keeps_explicit_cells_separate_from_full_readback() {
        let mut table = Table::default();
        for name in ["id", "label", "note"] {
            table
                .columns
                .insert(name.into(), Column::new("integer".parse().unwrap()));
        }
        table.primary_key = Some(PrimaryKey {
            name: None,
            columns: vec!["id".into()],
            storage_parameters: Default::default(),
            filegroup: None,
        });
        table.data = Some(TableData {
            mode: DataMode::Ensure,
            rows: [("1".into(), Row::default())].into(),
        });
        let omitted = DataDemand::of(&table).unwrap();
        assert_eq!(
            omitted.insert_columns(),
            [pbps_model::ColumnName::from("id")]
        );
        assert_eq!(
            omitted.data_columns(),
            [
                pbps_model::ColumnName::from("id"),
                pbps_model::ColumnName::from("label"),
                pbps_model::ColumnName::from("note")
            ]
        );
        assert_eq!(
            omitted.row_columns(),
            [
                pbps_model::ColumnName::from("label"),
                pbps_model::ColumnName::from("note")
            ]
        );
        let rows = &mut table.data.as_mut().unwrap().rows;
        rows.insert("2".into(), Row([("note".into(), Value::Null)].into()));
        rows.insert("3".into(), Row([("label".into(), Value::Int(3))].into()));
        assert_eq!(
            DataDemand::of(&table).unwrap().insert_columns(),
            [
                pbps_model::ColumnName::from("id"),
                pbps_model::ColumnName::from("label"),
                pbps_model::ColumnName::from("note")
            ]
        );
        table.data.as_mut().unwrap().rows.clear();
        assert!(
            DataDemand::of(&table).is_none(),
            "empty ensure has no statement demand"
        );
        table.data.as_mut().unwrap().mode = DataMode::Exact;
        let exact = DataDemand::of(&table).unwrap();
        assert!(!exact.inserts() && !exact.corrects() && exact.removes());
    }
}

/// Why a session that could not read the deployment lock cannot, as far as a
/// session with the same identity can see from the catalog (#822).
///
/// Asked only after the lock read has already failed, and only to choose
/// `doctor`'s remedy: a complete statement for the one gap the catalog shows,
/// or nothing to emit. It never changes the diagnosis. Each variant is a fact
/// that session observed, not one inferred from the failed read's error: a
/// denied lookup does not say whether the table exists, and on SQL Server a
/// table this user may not see reads exactly like one that is not there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LockReadGap {
    /// PostgreSQL: the ledger's schema exists and this role may not use it.
    /// Nothing about the table is asked: without the schema it cannot be the
    /// next gap, and a never-initialized database has no table to grant on.
    SchemaUsage,
    /// SQL Server: this user cannot see anything under the lock table's name
    /// — no metadata visibility, so whether it exists is not something this
    /// session can learn. Absent and hidden are the same answer here, and
    /// neither is taken as absent. A visible object of another kind under
    /// that name is not this: it is [`LockReadGap::Unexplained`].
    Hidden,
    /// The lock table exists, this session can see it, and it may not
    /// `SELECT` from it.
    TableSelect,
    /// Nothing this session can see explains the failure: the privileges it
    /// would need are held, the table is not where the catalog would show it,
    /// or the question itself could not be asked. Never a reason to invent a
    /// grant.
    Unexplained,
}

// ---------------------------------------------------------------------------
// What the server is and what the account holds
// ---------------------------------------------------------------------------
//
// Plain data the engines fill in their own words. They live here, not in the
// CLI, so that `pbps_db::engine::Engine` can return them and a third engine
// answers `doctor` in one place (#2798); nothing about them is serialized.

/// What the connected server can do, as far as a plan's statements care.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Capabilities {
    /// The edition this server runs, named as the operator would recognise
    /// it, where the engine *has* editions. `None` is "this engine has one
    /// edition" — a fact about the engine, not an edition that could not be
    /// read; a read that fails is the `Err` of the engine's `capabilities`.
    pub edition: Option<String>,
    /// Whether `strategy: online` is accepted at all (ADR-0003).
    pub supports_online: bool,
    /// Whether the statements the emitter writes for a module are accepted:
    /// `CREATE OR ALTER` arrived in SQL Server 2016 SP1, and an older server
    /// rejects every module statement in a plan. `None` where the version
    /// that decides it was not read.
    pub supports_create_or_alter: Option<bool>,
}

/// A permission the deployment needs and the connected account does not hold,
/// with the securable already spelled the way this engine's `GRANT` names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermissionGap {
    pub permission: &'static str,
    pub securable: String,
    pub why: String,
}

/// What `doctor` learns about the connected account.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Permissions {
    pub gaps: Vec<PermissionGap>,
    /// What the account lacks that only some plans need, each with what it
    /// would allow: advice, never a gap (#1644).
    pub advised: Vec<PermissionGap>,
    /// The managed schemas the database does not have yet.
    pub absent_schemas: BTreeSet<String>,
    /// What could not be asked without trying it, each with why. Neither a
    /// gap nor an all-clear: `doctor` says it was not checked.
    pub unasked: Vec<PermissionGap>,
}

// ---------------------------------------------------------------------------
// The runway of a RANGE-partitioned table (#1789, DEC-1789.2)
// ---------------------------------------------------------------------------

/// A parent the declarations hold that the runway question can be asked of:
/// a RANGE-partitioned table of one key column whose partitions pbps declares.
///
/// Read off the declarations like the rest of [`Ask`], and engine-free: which
/// parents there are and which ranges the declarations give them. What the
/// engine holds, where the newest rows are and how far the series reaches is
/// each engine's (`pbps_pg::doctor::runway`). A parent of several key columns
/// has no single frontier, and one declared `partitions: external` has its
/// partitions made by another tool, so neither is here (DEC-1789.2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PartitionedParent {
    /// The parent, as declared. A pending rename is followed by the engine,
    /// through the recorded identities, as the permission question is.
    pub name: ObjectName,
    /// The ranges its declared partitions take, in name order. A DEFAULT
    /// partition takes none.
    pub ranges: Vec<DeclaredRange>,
}

/// One declared range partition: the key's single column from one datum
/// (inclusive) to another (exclusive).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeclaredRange {
    pub partition: ObjectName,
    pub from: pbps_model::BoundDatum,
    pub to: pbps_model::BoundDatum,
}

impl PartitionedParent {
    /// Every declared parent the question applies to.
    #[must_use]
    pub fn all(schema: &pbps_model::Schema) -> Vec<Self> {
        use pbps_model::PartitionBound;
        let mut ranges: BTreeMap<&ObjectName, Vec<DeclaredRange>> = BTreeMap::new();
        for (name, table) in &schema.tables {
            let Some(of) = &table.partition_of else {
                continue;
            };
            // A bound of any other arity is the declarations' fault, which
            // `validate` reports; it is no range for this question.
            if let PartitionBound::Range { from, to } = &of.bound
                && let ([from], [to]) = (from.as_slice(), to.as_slice())
            {
                ranges.entry(&of.parent).or_default().push(DeclaredRange {
                    partition: name.clone(),
                    from: from.clone(),
                    to: to.clone(),
                });
            }
        }
        schema
            .tables
            .iter()
            .filter(|(_, table)| {
                table.partition_of.is_none()
                    && table
                        .partition_by
                        .as_ref()
                        .is_some_and(|by| !by.external && by.columns.len() == 1)
            })
            .map(|(name, _)| Self {
                name: name.clone(),
                ranges: ranges.remove(name).unwrap_or_default(),
            })
            .collect()
    }
}

/// What `doctor` asks about the partitioned parents (DEC-1789.2).
#[derive(Debug, Clone, Copy)]
pub struct RunwayAsk<'a> {
    pub parents: &'a [PartitionedParent],
    /// `partition_runway:` as written, or `None` for the default: twice the
    /// newest partition's width. The engine reads the text, since only it
    /// knows what the key's values are.
    pub horizon: Option<&'a str>,
}

/// What the engine found, for the parents it has something to say about.
///
/// A parent with nothing here is one with nothing to report: a series that
/// reaches the horizon, a table with no rows, a DEFAULT holding no row of a
/// range the declarations hold and the database lacks, a parent this
/// database does not have yet, or one the question does not apply to (an
/// engine without RANGE partitions answers with an empty report).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RunwayReport {
    pub parents: Vec<ParentRunway>,
}

/// The two findings one parent can carry, each present or absent on its own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParentRunway {
    /// The parent as declared.
    pub parent: ObjectName,
    pub runway: Option<Runway>,
    pub default_rows: Option<DefaultRows>,
}

/// Whether a parent's partitions reach far enough past its rows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Runway {
    Short(ShortRunway),
    /// The question could not be answered, for this reason. Never read as a
    /// series that is long enough.
    Unknown(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShortRunway {
    /// Where the database's partitions end.
    pub frontier: String,
    /// Where the partition holding the newest rows starts (or, for one with
    /// no lower end, where it ends).
    pub held_from: String,
    /// What the horizon asks the series to reach.
    pub reach: Reach,
    /// How the horizon is stated: the configured text, or the default's words.
    pub horizon: String,
    /// The newest partition's width as `--every` spells it, when it can be.
    pub every: Option<String>,
    /// Whether the declarations already reach as far as the horizon asks, so
    /// that what is missing is a plan applied and not a partition declared.
    pub declared_covers: bool,
    /// The parent's DEFAULT partition, where the rows past the frontier land.
    pub default: Option<ObjectName>,
}

/// What a horizon asks of a series, worked out against the partition that
/// holds the newest rows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reach {
    /// The series should end at or after this key value, as the engine
    /// prints it.
    Until(String),
    /// This many partitions should end after where the newest rows start, the
    /// one holding them the first.
    Partitions(u32),
    /// The series should run past this edge of the key's axis (the last year
    /// the calendar supports, or the largest value of the key's type), which
    /// no partition with an upper end can reach: the horizon asks for a
    /// partition with no upper end (#2036). The edge is worded for the
    /// finding.
    Beyond(String),
}

/// Rows in a parent's DEFAULT partition that belong to partitions the
/// declarations hold and the database does not yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DefaultRows {
    Held {
        /// The DEFAULT partition, under the name the database has.
        default: ObjectName,
        /// The declared partitions the database lacks, in name order.
        missing: Vec<ObjectName>,
        /// Those of them whose range the DEFAULT holds a row of. Empty when
        /// which could not be read, and then it is one of `missing`.
        holding: Vec<ObjectName>,
    },
    /// The DEFAULT could not be read, for this reason.
    Unknown(String),
}

// ---------------------------------------------------------------------------
// What a plan's statements spend (`doctor --plan`, DEC-3443.1, DEC-3443.2):
// engine-free words, as for [`Ask`] (DECISIONS 417).
// ---------------------------------------------------------------------------

/// Where a right is held; the engine spells it as its `GRANT` does.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Securable {
    Schema(String),
    Relation(ObjectName),
    /// Columns of a relation. A privilege on them is held on the relation or
    /// on every one of them, since both engines grant `SELECT`, `INSERT`,
    /// `UPDATE` and `REFERENCES` per column (#215).
    Columns(ObjectName, BTreeSet<ColumnName>),
    /// Some column of a relation: a privilege held on the relation or on any
    /// one of its columns. `SELECT ... FOR UPDATE` asks `UPDATE` so, and a
    /// read that names no column asks `SELECT` so (measured, DEC-3443.2).
    AnyColumn(ObjectName),
    /// Every table whose foreign key references this one or a table above
    /// it, found when the question is asked: a row delete's guard and a move
    /// out of a DEFAULT read them inside their statements, and the plan does
    /// not name them. The keys the plan drops before are left out.
    Referrers(ObjectName, BTreeSet<(ObjectName, String)>),
    /// Every table inheriting from this one that holds its own `NOT NULL` on
    /// the column, found when the question is asked: the statements a
    /// parent's loosening appends name each in a statement of their own
    /// (`clear_external_partitions`), and the plan lists none of them.
    Children(ObjectName, ColumnName),
    /// Every relation the data-trigger guard's closure locks beyond the table
    /// a write names (the tables its foreign-key actions write), found when
    /// the question is asked, as the guard finds them.
    Reached(pbps_dialect::RowWrite),
    /// Every sequence an insert calls `nextval` on: the ones the DEFAULTs of
    /// the columns it leaves out use, found in the catalog when the question
    /// is asked (a partition's DEFAULT names its root's sequence,
    /// DEC-2202.1). The write names the columns it supplies.
    Numbered(pbps_dialect::RowWrite),
    /// The sequence a column numbers by as the change starts, which the
    /// change gives up for another source: what a conversion reads the
    /// counter of. [`Securable::Grant`] of the same column names the sequence
    /// the column has once the change has run, which the change may create
    /// (DEC-3443.2); the two are different sequences, so a demand names which.
    Replaced(pbps_model::ColumnRef),
    Type(ObjectName),
    Routine(pbps_model::RoutineId),
    /// An extension, by name: extensions are not schema-qualified.
    Extension(String),
    Search(pbps_model::SearchKind, ObjectName),
    /// What a role grant names: grant authority is per target and overload.
    Grant(GrantTarget),
}

/// What has to be held on a [`Securable`].
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Right {
    /// A privilege, in the engine's own word: `SELECT`, `CREATE`, `USAGE`.
    Privilege(&'static str),
    /// Ownership, or membership of the owning role: how PostgreSQL authorizes
    /// DDL (decision 289).
    Ownership,
    /// What `DROP` asks: ownership of the object or of its schema.
    Drop,
    /// The authority to give a new object to the owner of this table, as
    /// `ALTER SEQUENCE ... OWNER TO` does for the sequence of a `serial`
    /// added to a table the login does not own: `SET` on the owning role
    /// (membership before 16) and that role's `CREATE` on the schema, which
    /// ownership of the table does not give (DEC-3443.2).
    GiveToOwner,
    /// This privilege with grant option, which ownership also gives: what a
    /// `GRANT` or `REVOKE` spends (decision 428).
    GrantOption(Permission),
    /// The authority of whoever granted this privilege to this role: a
    /// `REVOKE` removes only the entries its grantor made (decision 483,
    /// DEC-565.1).
    Revoke(pbps_model::RoleName, Permission),
    /// The right to create an extension: superuser, or `CREATE` on the
    /// database for a version the engine marks trusted.
    Install(String),
}

impl Right {
    /// Whether a `GRANT` or `REVOKE` of `permissions` can change whether
    /// this right is held. Ownership, a drop and a transfer to the owner are
    /// never changed by one: a grant moves privileges only. A privilege list
    /// is "any of", so any member in the set counts. The sets hold the
    /// privileges one by one, `ALL` already spelled out.
    #[must_use]
    pub fn affected_by(&self, permissions: &BTreeSet<Permission>) -> bool {
        // The word each privilege is written as in the demands; the
        // sequences of `serial-sequences` are granted `USAGE`.
        let word = |p: &Permission| match p {
            Permission::Select => "SELECT",
            Permission::Insert => "INSERT",
            Permission::Update => "UPDATE",
            Permission::Delete => "DELETE",
            Permission::References => "REFERENCES",
            Permission::Execute => "EXECUTE",
            Permission::Alter => "ALTER",
            Permission::ViewDefinition => "VIEW DEFINITION",
            Permission::Usage | Permission::SerialSequences => "USAGE",
            Permission::Create => "CREATE",
            Permission::Truncate => "TRUNCATE",
            Permission::Trigger => "TRIGGER",
            Permission::Maintain => "MAINTAIN",
        };
        match self {
            Self::Privilege(list) => {
                (list.split(", ")).any(|member| permissions.iter().any(|p| word(p) == member))
            }
            Self::GrantOption(p) | Self::Revoke(_, p) => {
                (permissions.iter()).any(|q| word(q) == word(p))
            }
            Self::Ownership | Self::Drop | Self::GiveToOwner | Self::Install(_) => false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Demand {
    pub right: Right,
    pub on: Securable,
    /// The statement runs without it and does less: advice, never a gap
    /// (PostgreSQL's `ANALYZE` warns and skips a table it may not analyze).
    pub advised: bool,
    /// The statement that spends it runs only while this name differs from
    /// the one the statement gives it: a rename guarded by `IF <> new name`.
    /// Asked of the catalog as it is before the plan (DEC-3443.5).
    pub renaming: Option<Renaming>,
}

/// An object a statement renames only where it does not already carry the
/// new name, found as the statement finds it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Renaming {
    /// The clone on `partition` of `parent`'s index `index`, which a detach
    /// renames to `to`.
    IndexClone {
        partition: ObjectName,
        parent: ObjectName,
        index: String,
        to: String,
    },
    /// The sequence a column owns, which a retune renames to `to`, in the
    /// column's schema.
    Sequence {
        column: pbps_model::ColumnRef,
        to: String,
    },
}

impl Renaming {
    /// The same object as named before the plan's renames, by the way
    /// `Securable::before_rename` follows a relation and a column.
    #[must_use]
    pub fn before(self, earlier: impl Fn(Securable) -> Securable) -> Self {
        let table = |t: ObjectName| {
            if let Securable::Relation(was) = earlier(Securable::Relation(t.clone())) {
                was
            } else {
                t
            }
        };
        match self {
            Self::IndexClone {
                partition,
                parent,
                index,
                to,
            } => Self::IndexClone {
                partition: table(partition),
                parent: table(parent),
                index,
                to,
            },
            Self::Sequence { column, to } => {
                let was = earlier(Securable::Replaced(column.clone()));
                let column = if let Securable::Replaced(was) = was {
                    was
                } else {
                    column
                };
                Self::Sequence { column, to }
            }
        }
    }
}

impl Demand {
    #[must_use]
    pub fn new(right: Right, on: Securable) -> Self {
        Self {
            right,
            on,
            advised: false,
            renaming: None,
        }
    }

    /// Asked only while `renaming` is still to be done.
    #[must_use]
    pub fn while_renaming(mut self, renaming: Renaming) -> Self {
        self.renaming = Some(renaming);
        self
    }
}

/// What one change spends, and what it leaves behind for the changes after
/// it: the securables it creates and the ones it renames.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Demands {
    pub needs: Vec<Demand>,
    /// Owned by the apply login once this change has run, so a later
    /// ownership demand on one is met without a question.
    pub creates: Vec<Securable>,
    /// `(from, to)`: a later demand on `to` is asked of `from`, the name the
    /// database has while nothing has run.
    pub renames: Vec<(Securable, Securable)>,
    /// Foreign keys this change drops, as `(table, constraint)`: gone before a
    /// later statement reads the referrers (decision 513).
    pub drops_keys: Vec<(ObjectName, String)>,
    /// The `serial` columns this change gives a new sequence: an insert that
    /// leaves one out later calls `nextval` on a sequence the catalog does
    /// not hold yet, as a [`Securable::Grant`] of it names it.
    pub serials: Vec<pbps_model::ColumnRef>,
    /// The columns whose DEFAULT this change removes or replaces: an insert
    /// after it no longer calls what the catalog's DEFAULT of the column
    /// called before the plan, nor does a later `nextval` of the old serial.
    pub defaults_gone: Vec<pbps_model::ColumnRef>,
}

impl Securable {
    /// The creations that make the apply login the owner of this securable:
    /// itself, and the one it hangs from. [`Self::owned_through`] is defined
    /// by this list, so a walk can look a creation up by key instead of
    /// scanning every creation for each demand.
    #[must_use]
    pub fn owners(&self) -> Vec<Self> {
        let mut owners = vec![self.clone()];
        match self {
            Self::Grant(GrantTarget::Object(o)) => owners.push(Self::Relation(o.clone())),
            Self::Grant(GrantTarget::Sequence(s)) => owners.push(Self::Relation(s.table.clone())),
            Self::Replaced(s) => {
                owners.push(Self::Relation(s.table.clone()));
                // The sequence an earlier change of the plan created is the
                // one a later change gives up.
                owners.push(Self::Grant(GrantTarget::Sequence(s.clone())));
            }
            Self::Grant(GrantTarget::Routine(r)) => owners.push(Self::Routine(r.clone())),
            Self::Columns(t, _) | Self::AnyColumn(t) => owners.push(Self::Relation(t.clone())),
            Self::Schema(_)
            | Self::Relation(_)
            | Self::Referrers(..)
            | Self::Children(..)
            | Self::Reached(_)
            | Self::Numbered(_)
            | Self::Type(_)
            | Self::Routine(_)
            | Self::Extension(_)
            | Self::Search(..)
            | Self::Grant(GrantTarget::Schema(_)) => {}
        }
        owners
    }

    /// Whether a creation of `created` makes the apply login the owner of
    /// this securable.
    #[must_use]
    pub fn owned_through(&self, created: &Self) -> bool {
        self.owners().contains(created)
    }

    /// The table this securable is on or of, where it has one: the key a
    /// rename of that table (or of one of its columns) is found by. Every
    /// shape [`Self::before_rename`] reads a table from is here.
    #[must_use]
    pub fn table(&self) -> Option<&ObjectName> {
        match self {
            Self::Relation(t)
            | Self::Columns(t, _)
            | Self::AnyColumn(t)
            | Self::Referrers(t, _)
            | Self::Children(t, _)
            | Self::Grant(GrantTarget::Object(t)) => Some(t),
            Self::Reached(w) | Self::Numbered(w) => Some(&w.table),
            Self::Grant(GrantTarget::Sequence(c)) | Self::Replaced(c) => Some(&c.table),
            Self::Schema(_)
            | Self::Type(_)
            | Self::Routine(_)
            | Self::Extension(_)
            | Self::Search(..)
            | Self::Grant(GrantTarget::Routine(_) | GrantTarget::Schema(_)) => None,
        }
    }

    /// Whether a rename of a column of its table can change how this
    /// securable is named: exactly the shapes [`Self::before_rename`] reads a
    /// column rename into. A securable that names no column is moved by a
    /// rename of its table alone.
    #[must_use]
    pub fn names_columns(&self) -> bool {
        match self {
            Self::Columns(..)
            | Self::Children(..)
            | Self::Reached(_)
            | Self::Numbered(_)
            | Self::Replaced(_)
            | Self::Grant(GrantTarget::Sequence(_)) => true,
            Self::Schema(_)
            | Self::Relation(_)
            | Self::AnyColumn(_)
            | Self::Referrers(..)
            | Self::Type(_)
            | Self::Routine(_)
            | Self::Extension(_)
            | Self::Search(..)
            | Self::Grant(
                GrantTarget::Object(_) | GrantTarget::Routine(_) | GrantTarget::Schema(_),
            ) => false,
        }
    }

    /// This securable as named before the rename `from` → `to` ran, where it
    /// names `to`. A rename of a relation moves every securable on it; a
    /// rename of one column moves that column of a column set.
    #[must_use]
    pub fn before_rename(&self, from: &Self, to: &Self) -> Self {
        if self == to {
            return from.clone();
        }
        let mut back = self.clone();
        match (&mut back, from, to) {
            (
                Self::Relation(t)
                | Self::Columns(t, _)
                | Self::AnyColumn(t)
                | Self::Referrers(t, _)
                | Self::Children(t, _)
                | Self::Grant(GrantTarget::Object(t)),
                Self::Relation(was),
                Self::Relation(now),
            ) if t == now => *t = was.clone(),
            // A write's table and the columns it names, folded by the same
            // translation apply's guard spells a write with.
            (Self::Reached(w) | Self::Numbered(w), Self::Relation(was), Self::Relation(now))
                if &w.table == now =>
            {
                if let Some(back) = w.renamed(|_| Some(was.clone()), |c| c.name.clone()) {
                    *w = back;
                }
            }
            (
                Self::Reached(w) | Self::Numbered(w),
                Self::Columns(_, was),
                Self::Columns(table, now),
            ) if &w.table == table && now.len() == 1 => {
                let renamed = |c: &pbps_model::ColumnRef| match was.first() {
                    Some(was) if now.contains(&c.name) => was.clone(),
                    _ => c.name.clone(),
                };
                if let Some(back) = w.renamed(|t| Some(t.clone()), renamed) {
                    *w = back;
                }
            }
            (
                Self::Grant(GrantTarget::Sequence(c)) | Self::Replaced(c),
                Self::Relation(was),
                Self::Relation(now),
            ) if &c.table == now => {
                c.table = was.clone();
            }
            (Self::Children(t, c), Self::Columns(_, was), Self::Columns(table, now))
                if t == table && now.len() == 1 && now.contains(c) =>
            {
                if let Some(was) = was.first() {
                    *c = was.clone();
                }
            }
            (Self::Columns(t, columns), Self::Columns(_, was), Self::Columns(table, now))
                if t == table && now.len() == 1 && columns.is_superset(now) =>
            {
                columns.retain(|c| !now.contains(c));
                columns.extend(was.iter().cloned());
            }
            // A serial column's sequence is found by its table and column.
            (
                Self::Grant(GrantTarget::Sequence(c)) | Self::Replaced(c),
                Self::Columns(_, was),
                Self::Columns(table, now),
            ) if &c.table == table && now.contains(&c.name) => {
                if let Some(was) = was.first() {
                    c.name = was.clone();
                }
            }
            _ => {}
        }
        back
    }
}

/// Whether the account holds one asked right, from best to worst.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Holding {
    Held,
    /// Not known: an earlier `GRANT` or `REVOKE` in the plan changes it for
    /// a role the account inherits from, so the answer now is not the one apply
    /// meets.
    Unverified,
    /// Not known: the right is asked only while a rename the plan may not
    /// need still runs, and the catalog could not say whether it does
    /// (DEC-3443.5). Kept apart from [`Holding::Unverified`], whose reason is
    /// an inherited role, so the report never gives one's reason for the other.
    Unread,
    Missing,
    /// The securable is not there, so nothing can be held on it.
    Absent,
}

impl From<bool> for Holding {
    fn from(held: bool) -> Self {
        if held { Self::Held } else { Self::Missing }
    }
}

/// One right the engine asked, spelled as its `GRANT` does. One demand can
/// answer as several: the referrers of a table are the tables it finds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Answer {
    /// The index of the demand in the list asked.
    pub asked: usize,
    pub right: String,
    pub on: String,
    pub holding: Holding,
    /// What repairs it, written by the engine where the answer was made and
    /// its structure was still known; set only on a missing right.
    pub remedy: Option<Remedy>,
}

/// What repairs a missing right: a statement the engine accepts, or a
/// sentence naming what to do and who can. Never a guess at a statement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Remedy {
    /// `before`, the account, `after`: the account is a placeholder the
    /// operator fills in, since its name is not known here.
    Statement {
        before: String,
        after: String,
    },
    Instruction(String),
}

/// One demand to ask, and whether an earlier statement of the plan creates
/// its securable: then only its default privileges can answer (decision 484).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Asked {
    pub demand: Demand,
    pub created: bool,
    /// The grantees of the `GRANT` and `REVOKE` changes earlier in the plan
    /// on the securable: where the account belongs to one, the right is
    /// [`Holding::Unverified`].
    pub regranted: BTreeSet<pbps_model::RoleName>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PlanRights {
    pub answers: Vec<Answer>,
    /// What every apply spends whatever the plan: the ledger and the lock,
    /// asked as the plan-free `doctor` asks them.
    pub every_apply: Vec<(PermissionGap, Remedy)>,
    /// What every apply needs that the database does not hold, as the
    /// engine's `GRANT` names it, with why: absent, never a missing right.
    pub every_apply_absent: Vec<(String, String)>,
}

#[cfg(test)]
mod demand_tests {
    use super::*;

    fn t(name: &str) -> ObjectName {
        name.parse().unwrap()
    }

    #[test]
    fn a_rename_moves_every_securable_on_the_relation_back_to_its_old_name() {
        let (from, to) = (
            Securable::Relation(t("app.a")),
            Securable::Relation(t("app.b")),
        );
        let columns = Securable::Columns(t("app.b"), ["id".into()].into());
        assert_eq!(
            columns.before_rename(&from, &to),
            Securable::Columns(t("app.a"), ["id".into()].into())
        );
        let grant = Securable::Grant(GrantTarget::Object(t("app.b")));
        assert_eq!(
            grant.before_rename(&from, &to),
            Securable::Grant(GrantTarget::Object(t("app.a")))
        );
        let any = Securable::AnyColumn(t("app.b"));
        assert_eq!(
            any.before_rename(&from, &to),
            Securable::AnyColumn(t("app.a"))
        );
        // Negative: a securable on another relation is left alone.
        assert_eq!(
            Securable::AnyColumn(t("app.c")).before_rename(&from, &to),
            Securable::AnyColumn(t("app.c"))
        );
        let other = Securable::Relation(t("app.c"));
        assert_eq!(other.before_rename(&from, &to), other);
    }

    #[test]
    fn a_grant_changes_only_the_privileges_it_names() {
        let moved: BTreeSet<Permission> = [Permission::Update, Permission::Truncate].into();
        // A list is "any of": one member moved is enough.
        assert!(Right::Privilege("UPDATE").affected_by(&moved));
        assert!(Right::Privilege("USAGE, UPDATE").affected_by(&moved));
        assert!(Right::Privilege("INSERT, UPDATE, DELETE, TRUNCATE").affected_by(&moved));
        assert!(Right::GrantOption(Permission::Update).affected_by(&moved));
        // The sequences of `serial-sequences` are granted `USAGE`.
        let serial: BTreeSet<Permission> = [Permission::SerialSequences].into();
        assert!(Right::Privilege("USAGE").affected_by(&serial));
        // Negatives: another privilege, and the rights no grant moves.
        assert!(!Right::Privilege("SELECT").affected_by(&moved));
        assert!(!Right::Privilege("USAGE, SELECT").affected_by(&moved));
        assert!(!Right::GrantOption(Permission::Select).affected_by(&moved));
        for right in [Right::Ownership, Right::Drop, Right::GiveToOwner] {
            assert!(!right.affected_by(&moved), "{right:?}");
        }
    }

    #[test]
    fn a_column_rename_moves_only_that_column_of_a_set() {
        let from = Securable::Columns(t("app.t"), ["old".into()].into());
        let to = Securable::Columns(t("app.t"), ["new".into()].into());
        let set = Securable::Columns(t("app.t"), ["id".into(), "new".into()].into());
        assert_eq!(
            set.before_rename(&from, &to),
            Securable::Columns(t("app.t"), ["id".into(), "old".into()].into())
        );
        let elsewhere = Securable::Columns(t("app.u"), ["new".into()].into());
        assert_eq!(elsewhere.before_rename(&from, &to), elsewhere);
    }

    #[test]
    fn a_column_rename_moves_the_sequence_of_that_column_back_to_its_old_name() {
        let from = Securable::Columns(t("app.t"), ["old".into()].into());
        let to = Securable::Columns(t("app.t"), ["new".into()].into());
        let sequence = |table: &str, column: &str| {
            Securable::Grant(GrantTarget::Sequence(t(table).column(column)))
        };
        assert_eq!(
            sequence("app.t", "new").before_rename(&from, &to),
            sequence("app.t", "old")
        );
        // Negatives: another column's sequence, and the same column name on
        // another table, are left alone.
        let other = sequence("app.t", "id");
        assert_eq!(other.before_rename(&from, &to), other);
        let elsewhere = sequence("app.u", "new");
        assert_eq!(elsewhere.before_rename(&from, &to), elsewhere);
    }

    #[test]
    fn creation_owns_grants_and_columns_on_what_it_created_and_nothing_else() {
        let created = Securable::Relation(t("app.t"));
        assert!(Securable::Grant(GrantTarget::Object(t("app.t"))).owned_through(&created));
        assert!(Securable::Columns(t("app.t"), BTreeSet::new()).owned_through(&created));
        assert!(Securable::AnyColumn(t("app.t")).owned_through(&created));
        assert!(!Securable::AnyColumn(t("app.u")).owned_through(&created));
        assert!(!Securable::Relation(t("app.u")).owned_through(&created));
        assert!(!Securable::Schema("app".into()).owned_through(&created));
    }

    /// The pairwise rule as it was written before the walk looked creations
    /// up by key (`owners`): the two must agree on every pair.
    fn scanned(on: &Securable, created: &Securable) -> bool {
        match (on, created) {
            (Securable::Grant(GrantTarget::Object(o)), Securable::Relation(c)) => o == c,
            (
                Securable::Grant(GrantTarget::Sequence(s)) | Securable::Replaced(s),
                Securable::Relation(c),
            ) => &s.table == c,
            (Securable::Replaced(s), Securable::Grant(GrantTarget::Sequence(c))) => s == c,
            (Securable::Grant(GrantTarget::Routine(r)), Securable::Routine(c)) => r == c,
            (Securable::Columns(t, _) | Securable::AnyColumn(t), Securable::Relation(c)) => t == c,
            _ => on == created,
        }
    }

    #[test]
    fn a_creation_is_found_by_key_exactly_where_the_pairwise_rule_found_it() {
        let seq = |table: &str, column: &str| t(table).column(column);
        let all = [
            Securable::Schema("app".into()),
            Securable::Relation(t("app.t")),
            Securable::Relation(t("app.u")),
            Securable::Columns(t("app.t"), ["a".into()].into()),
            Securable::Columns(t("app.t"), BTreeSet::new()),
            Securable::AnyColumn(t("app.t")),
            Securable::AnyColumn(t("app.u")),
            Securable::Grant(GrantTarget::Object(t("app.t"))),
            Securable::Grant(GrantTarget::Object(t("app.u"))),
            Securable::Grant(GrantTarget::Schema("app".into())),
            Securable::Grant(GrantTarget::Sequence(seq("app.t", "id"))),
            Securable::Grant(GrantTarget::Sequence(seq("app.u", "id"))),
            Securable::Grant(GrantTarget::Routine("app.f(integer)".parse().unwrap())),
            Securable::Grant(GrantTarget::Routine("app.g(integer)".parse().unwrap())),
            Securable::Replaced(seq("app.t", "id")),
            Securable::Replaced(seq("app.t", "n")),
            Securable::Routine("app.f(integer)".parse().unwrap()),
            Securable::Routine("app.g(integer)".parse().unwrap()),
            Securable::Extension("hstore".into()),
        ];
        for on in &all {
            for created in &all {
                assert_eq!(
                    on.owned_through(created),
                    scanned(on, created),
                    "{on:?} through {created:?}"
                );
            }
        }
    }
}
