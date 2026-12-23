//! The dialect abstraction.
//!
//! # Boundaries
//!
//! `pbps-model`, `pbps-load` and `pbps-diff` know nothing about any database.
//! All knowledge of "is this type valid", "how is this change written as SQL" and
//! "do these two identifiers name the same thing" is concentrated in the
//! implementations here (SPEC §11.2).
//!
//! # Why this is split into two traits
//!
//! [`Dialect`] is pure and touches no network, and it is all that Phase 1's diff
//! and Phase 2's planner need. Connection-bound capabilities (introspection,
//! rename impact analysis) are left to Phase 3's `DialectDb`, which is when async
//! and a database driver enter the picture. Binding them together would force
//! Phase 1's tests to drag a runtime along.
//!
//! # The PostgreSQL check done in Phase 0
//!
//! This interface was deliberately validated against PG as a second hypothetical
//! implementation. The four most easily missed differences all fit:
//!
//! | Difference | PostgreSQL | SQL Server | How the interface accommodates it |
//! |---|---|---|---|
//! | Unquoted identifiers | folded to lowercase | kept as written | [`Dialect::fold_ident`] |
//! | One change, several statements | a view rebuild is `DROP`, `CREATE` and a `GRANT` per permission | a cross-schema table rename is `sp_rename` plus `ALTER SCHEMA TRANSFER` | [`Dialect::emit`] returns a `Vec` |
//! | Effect of a rename on views | updated automatically | definition text goes stale | left to Phase 3's `DialectDb` |
//! | Batch separation | not needed | some DDL needs its own batch | [`Statement::own_batch`] |
//!
//! The second row once read "type + nullability change: PostgreSQL needs two
//! statements, SQL Server merges them". Measured, PostgreSQL takes both in one
//! `ALTER TABLE`; the `Vec` stands for the reasons above (ADR-0011, Amendment
//! 1). A false reason under a true conclusion is the worse error, because
//! nothing downstream fails to expose it.
//!
//! If adding a dialect later requires changing `pbps-model`, this abstraction was
//! drawn in the wrong place.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};

pub mod compared;
pub mod count_probes;
pub mod creation;
pub mod drop_requirements;
pub mod engine_effects;
pub mod estimate;
pub mod last_column;
pub mod lower;
pub mod plan_rows;
pub mod predicate;
pub mod routines;
pub mod slots;
pub mod support;
#[doc(hidden)]
pub mod test_answers;
#[doc(hidden)]
pub use test_answers::t as __t;
pub mod types;

/// Engine-owned evidence determines which retained expressions compare equal (#2798).
pub trait RetainedComparison {
    fn rewrite(&self, before: &mut Schema, after: &Schema);
}

#[cfg(test)]
use pbps_model::ChangeSet;
use pbps_model::ColumnChange;
use pbps_model::ConstraintChange;
use pbps_model::IndexChange;
use pbps_model::PartitionChange;
use pbps_model::RowChange;
use pbps_model::TablePropertyChange;
use pbps_model::module::{CodeToken, code_tokens};
use pbps_model::{
    Change, ColumnType, Module, ModuleId, ModuleKind, ObjectName, Partitions, RiskClass, Role,
    RoutineArg, Schema, SessionZone, Strategy, Table, TableName,
};

/// A parent's index, key or exclusion constraint, of which the engine builds a
/// copy on each of its partitions (DEC-3108.1).
#[derive(Debug, Clone, Copy)]
pub enum PartitionCopy<'a> {
    PrimaryKey,
    Unique(&'a pbps_model::UniqueConstraint),
    Index(&'a pbps_model::Index),
    Exclusion(&'a pbps_model::ExclusionConstraint),
}

/// What a dialect refuses, in a sentence that names the object it refused.
///
/// Message fields contain prose whose artifact-controlled operands have already
/// been rendered with `.shown()` or `Escaped` (DEC-2084.1). `Display` preserves
/// the tool's text; canonical type spellings and failed identifiers are single
/// values and retain their own escaping here.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum DialectError {
    #[error("{operation} for `{}` cannot be emitted before blocking rewrites are enabled", table.shown())]
    RebuildUnavailable {
        operation: &'static str,
        table: pbps_model::TableName,
    },
    #[error("{dialect} has no type `{}`", pbps_model::escape::Escaped(.ty))]
    UnknownType { dialect: &'static str, ty: String },

    #[error(
        "wrong number of arguments for `{}` in {dialect}: {}",
        pbps_model::escape::Escaped(.ty),
        .detail
    )]
    BadTypeArity {
        dialect: &'static str,
        ty: String,
        detail: String,
    },

    #[error(
        "{dialect} does not support {}",
        .feature
    )]
    Unsupported {
        dialect: &'static str,
        feature: String,
    },

    #[error(
        "the identifier `{}` cannot be written into SQL safely",
        pbps_model::escape::Escaped(.0)
    )]
    UnquotableIdent(String),

    /// A part of a dialect this build has not implemented **yet**.
    ///
    /// Distinct from [`DialectError::Unsupported`], and the distinction is the
    /// whole reason it exists: "this database has no such feature" and "pbps
    /// cannot do this here yet" send a reader to two different places, and a
    /// dialect arriving one step at a time (Phase 5) would otherwise have to
    /// tell the first lie to report the second. Returning an empty answer
    /// instead is the one thing neither may do — a plan that applies cleanly
    /// and changes nothing is the silent wrong answer.
    #[error(
        "the {dialect} dialect does not implement {} yet",
        .part
    )]
    NotBuilt { dialect: &'static str, part: String },

    /// A declaration that parses but that this dialect will not accept — a
    /// primary key over a column that does not exist, an IDENTITY on a type that
    /// cannot carry one. Distinct from [`DialectError::Unsupported`], which says
    /// "this database has no such feature"; this one says "this database has the
    /// feature, and you used it wrongly".
    #[error("{dialect}: {message}")]
    Invalid {
        dialect: &'static str,
        message: String,
    },

    /// A refusal whose producers already render every value individually.
    /// Kept for the bytea diagnostics that introduced this contract (#2081).
    #[error("{dialect}: {message}")]
    InvalidVerbatim {
        dialect: &'static str,
        message: String,
    },

    /// A change this dialect will not perform, with the statement a human runs
    /// instead.
    ///
    /// SQL keeps its original backslashes so the suggested statement names
    /// the same object. Controls and invisible characters make it a labelled
    /// preview instead: an inert spelling is not executable SQL (#2078).
    #[error("{dialect}: {why}. {}", by_hand(.statement))]
    ByHand {
        dialect: &'static str,
        why: String,
        statement: String,
    },
}

// SQL quoting has already happened at the producer. Escape controls without
// doubling SQL's literal backslashes; never offer a changed identity to paste.
fn by_hand(statement: &str) -> String {
    let preview = statement
        .split('\\')
        .map(|part| pbps_model::escape::Escaped(part).to_string())
        .collect::<Vec<_>>()
        .join("\\");
    if preview == statement {
        format!("Run it by hand, then plan again:\n\n    {statement}")
    } else {
        format!(
            "Statement preview only (not pasteable: the identifier contains controls or invisible characters):\n\n    {preview}\n\nRecreate the original identifier with your SQL client, then plan again."
        )
    }
}

/// The class a key's declaration should name, and why (DEC-3296.1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnnamedDefaultClass {
    /// What is wrong with the key, ending where the class to write begins.
    pub reason: String,
    /// The class the engine chooses: the one to write.
    pub class: pbps_model::OpClassRef,
}

/// How safe a type change is.
///
/// The criterion is **whether this kind of change can fail or change stored
/// values**, not whether today's data happens to be safe — inspecting data is a
/// runtime concern and has no place in the declarative layer (SPEC §7.2). A
/// conversion that always succeeds is still not `Safe` when it rewrites what
/// is stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TypeChangeRisk {
    /// No change, or a widening that keeps every stored value as it was
    /// (`int` → `bigint`, `varchar(50)` → `varchar(100)`).
    Safe,
    /// Narrowing or value-changing: may truncate or round (`varchar(50)` →
    /// `varchar(10)`, `time(7)` → `time(3)`), or changes values even though it
    /// cannot fail — the blank padding of `varchar(10)` → `char(100)`, SQL
    /// Server's zero bytes in `binary(8)` → `binary(16)`, a number rendered as
    /// text.
    Narrowing,
    /// Incompatible: the conversion itself may fail (`nvarchar` → `int`).
    Incompatible,
}

impl TypeChangeRisk {
    /// Maps to the risk class used by the gate. `Safe` needs no approval.
    pub const fn risk_class(self) -> Option<RiskClass> {
        match self {
            TypeChangeRisk::Safe => None,
            TypeChangeRisk::Narrowing | TypeChangeRisk::Incompatible => Some(RiskClass::Narrowing),
        }
    }
}

/// Why a value change needs a conversion supplied by its author.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConversionRequired {
    ArrayElements,
    Incompatible,
    SessionTimeZone,
}

/// Engine-owned probe material; statement and report construction stay with
/// their callers. A relabel never produces a cast probe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ValueProbe {
    None,
    Predicate {
        target: ColumnType,
        fails: String,
    },
    Using {
        target: ColumnType,
        expression: String,
        assignment_refuses: Option<String>,
    },
    Unchecked(&'static str),
}

/// One answer for admission, risk and probe semantics (#2461).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValueChangeVerdict {
    pub needs_using: Option<ConversionRequired>,
    pub risk: TypeChangeRisk,
    pub probe: ValueProbe,
}

/// What an engine binds a word of a stored text to over the columns of a table
/// (DEC-3540.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Binds {
    /// A column of the table.
    Column,
    /// Something else: a string, a call, a type, the Boolean literal, nothing.
    NotColumn,
    /// The engine cannot say, and the caller takes the strict way.
    CannotSay,
}

/// What a kept text is: where the engine holds it, which decides what it takes
/// (DEC-3540.1). A check takes a call an index refuses (`random()`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeptText {
    /// The expression of a check constraint.
    Check,
    /// The predicate of a partial index.
    IndexPredicate,
    /// An expression key of an index.
    IndexKey,
}

impl KeptText {
    /// The words a refusal calls it by.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Check => "check",
            Self::IndexPredicate => "index predicate",
            Self::IndexKey => "index key",
        }
    }
}

/// A name a plan moves that a kept text binds before or after it, with what it
/// binds in each state (DEC-3540.1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rebound {
    pub word: String,
    pub before: Binds,
    pub after: Binds,
}

/// A relation an engine creates with a table under a name it generates itself
/// (#465), with how to move a declared name out of its way (#990).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImplicitRelation {
    /// The name the engine generates.
    pub name: String,
    /// What it is, as a refusal names it.
    pub descriptor: String,
    /// What the author can change so a declared name stops meeting it. Naming
    /// the primary key moves only its index. An identity sequence is named
    /// after its table and column when it is created, but keeps that name
    /// when either is renamed later, so only the other object can move.
    pub remedy: &'static str,
    /// Whether the engine's retry also treats a constraint's name in the
    /// schema as taken, not only a relation's. PostgreSQL names a primary
    /// key's index with `ChooseRelationName(..., isconstraint = true)`, so a
    /// named check or foreign key at the key's first choice sends it to a
    /// fallback with no other generated name in play (#1112). An identity
    /// sequence's retry looks at relations only.
    pub yields_to_constraints: bool,
}

/// A type-definition boundary supplied by the emitter, never inferred from SQL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeclaredTypeStatement {
    pub uid: pbps_model::Uid,
    pub name: pbps_model::TypeRef,
    pub definition: Option<pbps_model::ManagedType>,
    /// This statement alters a standing domain in place, so the definition it
    /// leaves is held to the live domain by structure and not by the text of
    /// the catalog before the plan (DEC-1635.8).
    pub altered: bool,
    /// SQL the executor runs in the same transaction right after it has vetted
    /// the statement's definition: a domain's checks are added `NOT VALID`,
    /// vetted, and only then validated, which scans every row (DEC-1635.8).
    pub after_vet: Option<String>,
}

/// The text search object a statement brings into being or removes, supplied by the emitter:
/// a staged apply moves the identity it records with the statement that committed
/// (DEC-2728.2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchStatement {
    pub uid: pbps_model::Uid,
    pub name: pbps_model::SearchRef,
    /// `true` for the statement after which the object lives under `name` (the one that
    /// creates it, or renames it to `name`), `false` for the one that drops it.
    pub created: bool,
}

/// A package install, update or drop boundary supplied by the emitter, never
/// inferred from SQL: the executor vets the members the statement leaves against
/// the plan's pinned manifest in its own transaction (DEC-2447.6).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtensionStatement {
    pub uid: pbps_model::Uid,
    pub name: pbps_model::ObjectLocalName,
    pub phase: ExtensionPhase,
}

/// What an extension statement does, which decides what the executor checks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExtensionPhase {
    /// Vetted after only: the members it installed are the pinned ones.
    Create,
    /// Vetted before (the target is what the plan was made against, and what
    /// depends on the package is remembered) and after (the pinned result, and
    /// everything remembered still stands). `from` is the definition the
    /// package must hold when the statement starts (DEC-2447.10).
    Update { from: pbps_model::Extension },
    /// Vetted as an update is, without a version path: `from` is what the
    /// package holds when the statement starts, which is the version an update
    /// of the same plan leaves (DEC-2447.11).
    SetSchema { from: pbps_model::Extension },
    /// Vetted before (the manifest and the objects outside it) and confirmed
    /// after (everything sealed is gone) (DEC-2447.8).
    Drop,
}

/// One executable statement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Statement {
    pub sql: String,
    /// The recorded row requirement belongs to this drop, never inferred from SQL.
    pub drop_guard: Option<pbps_model::DropGuard>,
    /// Emitter-owned command boundaries for execution outside the approved plan.
    /// The rendered plan SQL stays unchanged; declaration text is never split.
    pub execution: Option<StatementExecution>,
    /// The declared type this statement leaves, vetted before its transaction commits.
    pub declared_type: Option<DeclaredTypeStatement>,

    /// The routine this statement replaces where it stands, whose conditions
    /// for that are asked again around it, in its transaction (#3438).
    pub replaces: Option<Box<pbps_model::ModuleId>>,

    /// The package this statement installs, vetted before its transaction commits.
    pub extension: Option<ExtensionStatement>,

    /// The text search object this statement is the first to create, or the one that drops it.
    pub search: Option<SearchStatement>,

    /// The change whose table expressions (CHECK, DEFAULT, generated) this
    /// statement is the first to introduce, judged before it runs (DEC-2563.4).
    pub introduces: Option<Box<pbps_model::Change>>,

    /// Reference-data writes that need an engine-specific execution guard.
    /// Derived by the emitter, never inferred by parsing the SQL.
    pub row_write: Option<RowWrite>,

    /// The table this statement rewrites or scans, whose existing expressions
    /// it re-evaluates as the deploying role (DEC-2563.9). Unlike `row_write` it
    /// is not a reference-data write, and a statement that carries both is a row
    /// write first.
    pub rewrites: Option<RowWrite>,

    /// An index this statement builds outside a transaction. The executor
    /// needs its identity to recover a failed build without parsing SQL.
    pub index_build: Option<IndexBuild>,

    /// Must be sent as a batch of its own.
    ///
    /// Some SQL Server DDL cannot share a batch with statements that reference it
    /// (adding a column and referencing it in the same batch fails to compile).
    ///
    /// PostgreSQL has one restriction of its own, and an earlier version of this
    /// comment said it had none: `CREATE INDEX CONCURRENTLY` cannot run inside a
    /// transaction block, and a multi-statement simple query *is* one — measured,
    /// `SET LOCAL search_path = s; CREATE INDEX CONCURRENTLY …` is refused where
    /// the same `CREATE` alone is accepted. So the concurrent build is alone in
    /// its batch, and it is [`Statement::non_transactional`] besides.
    pub own_batch: bool,

    /// Whether this statement can run inside a transaction.
    ///
    /// "One plan, one transaction, all or nothing" (SPEC §7.5) is only a
    /// promise the executor can keep if it knows in advance which statements
    /// would break it. A plan containing one of these **fails at plan time**,
    /// asking to be split into its own deployment — rather than being
    /// discovered halfway through an apply, with half the plan committed and no
    /// way back.
    ///
    /// Almost all DDL is transactional on SQL Server; the exceptions are
    /// specific (certain ONLINE index operations, full-text). Defaulting to
    /// `true` is therefore right, and the emitter marks the exceptions.
    pub transactional: bool,

    /// The object renames this statement performs, `(from, to)`, in order.
    ///
    /// # Why the emitter has to say this
    ///
    /// One [`pbps_model::TableChange::RenameTable`] can need two statements — SQL
    /// Server's `sp_rename` cannot move a table between schemas and `ALTER
    /// SCHEMA TRANSFER` cannot rename it — and between them the table carries a
    /// name that appears in neither the baseline nor the plan. A staged apply
    /// checkpoints after every statement, so that intermediate name is the only
    /// one under which the table can be found, and a checkpoint that cannot
    /// find it records the environment without it.
    ///
    /// Working the name out anywhere else would mean a second copy of the
    /// emitter's statement order, and the two would drift. The emitter knows
    /// what its own SQL does to a name, so it says so — the same reason SQL
    /// itself is written in exactly one place.
    ///
    /// Empty for every statement that renames nothing, which is nearly all of
    /// them.
    pub renames: Vec<(TableName, TableName)>,

    /// The role renames this statement performs, `(from, to)`, for the same
    /// reason: a staged checkpoint after `ALTER ROLE ... WITH NAME` has to
    /// find the role under its new name, or it records the environment
    /// without it and a resume cannot see what changed on it while paused.
    pub role_renames: Vec<(pbps_model::RoleName, pbps_model::RoleName)>,

    /// The objects this statement brings into being. A staged checkpoint
    /// scopes the environment by the identities the catalog had before the
    /// plan, and an object the plan just created is not among them — so a
    /// grant a new role gained, or a row a new table gained, while the
    /// deployment was paused went unseen by `--resume` and was recorded as
    /// clean by the closing entry. The executor adopts each of these into
    /// the live identities, under the uid the plan gave it, the moment the
    /// statement commits (DECISIONS 100).
    pub creates: Vec<Created>,

    /// The objects this statement drops, freeing their names.
    ///
    /// For the reason [`Statement::renames`] exists: one change can need
    /// more than one statement, and what holds a name *between* them is in
    /// neither the baseline nor the plan. A PostgreSQL module edit is a
    /// `DROP` and then a `CREATE` (ADR-0009 §3), and between the two the
    /// module's name is free. Only the emitter knows which of its statements
    /// lets go of it, so it says so here, and nothing derives it elsewhere
    /// (#1961).
    pub releases: Vec<Released>,

    /// The temporary CHECK a staged attach writes so that its attach skips
    /// the scan, on the two statements the executor treats otherwise
    /// (#1638, DEC-1638.1). `None` on every other statement.
    pub scan_check: Option<ScanCheck>,

    /// On the statement of a change that records a rehearsal, an `ATTACH` or a
    /// parent's index or exclusion, that change: apply compares the relations
    /// with the record just before the statement, in its transaction
    /// (DEC-1671.2, DEC-1671.3).
    pub rehearsal_pin: Option<Box<pbps_model::Change>>,

    /// On the first statement of a table rebuild. The statements need a
    /// transaction with foreign keys off, in which the database has first been
    /// asked what this holds (DEC-2950.25, DEC-2950.27). An executor that opens
    /// no such transaction refuses the statement.
    pub rebuild: Option<RebuildCheck>,

    /// What must hold before this statement of an edit of stored table texts
    /// runs (#3485).
    pub schema_edit: Option<Box<SchemaEditCheck>>,
}

/// What a rebuild's copy does with an added column it writes (SQLite,
/// DEC-3544.6, DEC-3544.8).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AddedByRebuild {
    /// The copy names the column and gives the rows that exist NULL.
    Null,
    /// The copy leaves the column out, and its default gives each row a value.
    Default,
    /// The copy leaves the column out and nothing fills it: a table that has
    /// rows is refused (a `NOT NULL` column with no default, or the default
    /// `NULL`).
    Nothing,
    /// The column becomes the table's rowid: the rows have no value for it, and
    /// the rebuild refuses a table that has them.
    Key,
}

/// What a table rebuild assumes of the database, which its statements cannot
/// find out for themselves: each of these they would pass over in silence.
///
/// The fields are not all of it. The statements restore only the declared
/// indexes, so whoever runs a marked statement must also refuse a table that has
/// a trigger, or anything `pbps_sqlite::rebuild::unrestatable` names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RebuildCheck {
    pub table: TableName,
    /// The columns as the statements find them, in the order the database
    /// holds them.
    pub columns: Vec<pbps_model::ColumnName>,
    /// The order the database holds the table's parts in, which the statements
    /// write back (DEC-3291.1). An engine acts by it, and a database whose
    /// order has moved would be written in another. Its index names are also
    /// the indexes the plan knows: any other is gone with the table.
    pub layout: pbps_model::StoredLayout,
    /// The database holds statistics for the table, which the statements then
    /// gather again.
    pub statistics: bool,
    /// The most rows the table may hold when the copy starts: the plan's cap
    /// (DEC-2950.30).
    pub max_rows: u64,
    /// The columns of the primary key are not what they were.
    pub key_changes: bool,
    /// On the first rebuild of a plan only: what all of them do to the order of
    /// the tables, which is asked once, of the order they leave behind
    /// (DEC-3291.3).
    pub sequence: Option<RebuildSequence>,
    /// The column that becomes the table's rowid.
    pub new_key: Option<NewKey>,
    /// The columns the rebuild writes for their default, each with the text of
    /// the default the plan took for one the engine cannot add: the copy gives
    /// a nullable one NULL and leaves a `NOT NULL` one to its default. The text
    /// only approximates the engine's own test and its reading of the value, so
    /// whoever runs the mark asks the engine, of each, before a row is written
    /// (SQLite, DEC-3544.7).
    pub written_for_default: Vec<(pbps_model::ColumnName, String)>,
    /// The table's triggers, which the statements write again from the stored
    /// text the plan carries. The table must hold these and no others, in this
    /// order, each with that text byte for byte (SQLite, DEC-2950.44).
    pub restated: Vec<pbps_model::Restated>,
}

/// What must hold before one statement of an edit of stored table texts runs
/// (SQLite, #3485). One edit holds every table retyped by edits that stand
/// together in the plan. Whoever runs the statements asks it, the rehearsal as
/// apply does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SchemaEditCheck {
    /// Before the switch is turned on: the view the edit creates and drops has
    /// its name free.
    Open,
    /// Before the texts are written: the switch is on, and each table's stored
    /// text is the one the plan was made against.
    Write(Vec<(TableName, String)>),
    /// Before the last statement: the switch is off, and each table is as its
    /// [`EditedText`] says and passes the engine's quick check.
    Confirm(Vec<EditedText>),
}

/// What one table of an edit is held to afterwards.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditedText {
    pub table: TableName,
    /// The stored text as edited.
    pub text: String,
    /// Each retyped column and the type it is now read under.
    pub types: Vec<(pbps_model::ColumnName, ColumnType)>,
}

/// What a plan's rebuilds do to the order the tables of a schema were made in:
/// each makes its table the newest one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RebuildSequence {
    /// The rebuilt tables, in the order the plan rebuilds them.
    pub rebuilds: Vec<WrittenTable>,
    /// The tables the plan creates. Each is made after the rebuilds and has no
    /// order to keep, and its keys can still connect two that have one.
    pub creates: Vec<WrittenTable>,
    /// The tables the plan drops, which have no order to keep. One whose name
    /// the plan renames a table into is not listed: it is gone before the first
    /// rebuild, and the name then means the table that stays.
    pub drops: Vec<TableName>,
    /// The triggers the plan drops, by name: a schema holds a name once.
    pub trigger_drops: Vec<String>,
    /// The table of each trigger the plan creates or restates.
    pub trigger_tables: Vec<TableName>,
}

/// One table a [`RebuildSequence`] writes, rebuilt or created.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WrittenTable {
    pub table: TableName,
    /// The foreign keys it is written with. Of a rebuilt table, a standing key
    /// none of them stays has no order to keep.
    pub foreign_keys: Vec<(pbps_model::ObjectLocalName, pbps_model::ForeignKey)>,
}

/// A rowid takes a number of its own wherever it is given no value, with no
/// error: what the rows have to give it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NewKey {
    /// Filled from the column that stood, so each row's rowid becomes its value.
    /// It must hold no NULL, which would be numbered without a word; a
    /// duplicate or a value that is no integer fails the copy.
    From(pbps_model::ColumnName),
    /// A column the rebuild adds, so the table must hold no row.
    Unfilled(pbps_model::ColumnName),
}

/// A staged attach's temporary CHECK, as the statement that adds or
/// validates it names it (#1638, DEC-1638.1).
///
/// Measured on 16 and 18, a `NOT VALID` check makes every read of its table
/// refuse as a fact the model cannot hold. So no checkpoint is taken after
/// the [`ScanCheckStep::Add`], and a [`ScanCheckStep::Validate`] that fails
/// takes the check out again before it reports, which leaves the database as
/// the last checkpoint recorded it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanCheck {
    pub table: TableName,
    pub name: pbps_model::ObjectLocalName,
    pub step: ScanCheckStep,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScanCheckStep {
    /// `ADD CONSTRAINT … NOT VALID`.
    Add,
    /// `VALIDATE CONSTRAINT`.
    Validate,
}

/// The reference-data operation performed by a guarded statement.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum RowOperation {
    /// Exactly the columns named in the emitted column list, which is how the
    /// guard knows which DEFAULTs the statement runs: a column the statement
    /// supplies does not run its DEFAULT. Empty when the list is not known, in
    /// which case every DEFAULT is judged (#2748).
    Insert {
        columns: std::collections::BTreeSet<pbps_model::ColumnName>,
    },
    /// Exactly the columns named in the emitted SET list.
    Update {
        columns: std::collections::BTreeSet<pbps_model::ColumnName>,
    },
    Delete,
    /// A statement that rewrites or scans the table's stored rows without being
    /// a row write of the plan's: a column retype that rebuilds the table, an
    /// `ADD COLUMN` that fills every row, `ANALYZE`. It fires no trigger; it
    /// re-evaluates the table's index expressions as the deploying role, and
    /// what else the scope says (#2563, DEC-2563.9).
    Rewrite {
        scope: RewriteScope,
    },
    /// A bulk `INSERT … SELECT` into a table the plan created (the copy of a
    /// rebuild). Its expressions run as a row insert's do; the triggers of a
    /// table that did not exist before the plan are not the guard's concern
    /// (#2563, DEC-2563.9). It names the columns it copies, and a column it
    /// supplies runs no DEFAULT, exactly as for an `Insert` (#2748).
    Copy {
        columns: std::collections::BTreeSet<pbps_model::ColumnName>,
    },
}

/// What a rewrite re-evaluates besides the table's indexes, which every rewrite
/// rebuilds (measured on 16 and 18: a persistence switch, `ADD COLUMN`, a retype
/// and `SET EXPRESSION` each evaluated every index expression and filter).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum RewriteScope {
    /// The indexes alone: a persistence switch, `ADD COLUMN`, `ANALYZE`.
    Indexes,
    /// The indexes, the CHECKs that mention one column, and the CHECKs of the
    /// domain the column has afterwards: a retype and `SET EXPRESSION` validate
    /// the constraints on the column they recompute.
    Column {
        column: pbps_model::ColumnName,
        domain: ColumnDomain,
    },
    /// A rewrite nobody has measured: judged as a row insert is, defaults and
    /// policies aside, because an unmeasured rewrite is not a free one.
    Unmeasured,
}

/// The domain a rewritten column has once the statement has run.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum ColumnDomain {
    /// The type it has now: its domain, if it has one, validates the new values.
    Unchanged,
    /// The type it is changed to.
    Becomes(pbps_model::TypeRef),
    /// A type that is no domain: the domain it has now goes with the old type.
    Leaves,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowWrite {
    pub table: TableName,
    pub operation: RowOperation,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexBuild {
    pub table: TableName,
    pub name: pbps_model::ObjectLocalName,
}

/// An object a statement creates, for a staged checkpoint to adopt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Created {
    Table(TableName),
    Column(TableName, pbps_model::ColumnName),
    Role(pbps_model::RoleName),
}

/// An object a statement drops, freeing its name ([`Statement::releases`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Released {
    Module(ModuleId),
}

/// One native command per item, with cleanup attempted even after refusal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatementExecution {
    pub commands: Vec<String>,
    pub cleanup: Option<String>,
}

impl Statement {
    pub fn new(sql: impl Into<String>) -> Self {
        Self {
            sql: sql.into(),
            drop_guard: None,
            execution: None,
            declared_type: None,
            replaces: None,
            extension: None,
            search: None,
            introduces: None,
            row_write: None,
            rewrites: None,
            index_build: None,
            own_batch: false,
            transactional: true,
            renames: Vec::new(),
            role_renames: Vec::new(),
            creates: Vec::new(),
            releases: Vec::new(),
            scan_check: None,
            rehearsal_pin: None,
            rebuild: None,
            schema_edit: None,
        }
    }

    /// Records that this statement adds or validates a staged attach's
    /// temporary CHECK `name` on `table`.
    pub fn scan_check(
        mut self,
        table: TableName,
        name: impl Into<pbps_model::ObjectLocalName>,
        step: ScanCheckStep,
    ) -> Self {
        self.scan_check = Some(ScanCheck {
            table,
            name: name.into(),
            step,
        });
        self
    }

    pub fn writing_rows(mut self, table: TableName, operation: RowOperation) -> Self {
        self.row_write = Some(RowWrite { table, operation });
        self
    }

    pub fn building_index(
        mut self,
        table: TableName,
        name: impl Into<pbps_model::ObjectLocalName>,
    ) -> Self {
        self.index_build = Some(IndexBuild {
            table,
            name: name.into(),
        });
        self
    }

    /// Records that this statement moves `from` to `to`.
    pub fn renaming(mut self, from: TableName, to: TableName) -> Self {
        self.renames.push((from, to));
        self
    }

    /// Records that this statement renames the role `from` to `to`.
    pub fn renaming_role(
        mut self,
        from: impl Into<pbps_model::RoleName>,
        to: impl Into<pbps_model::RoleName>,
    ) -> Self {
        self.role_renames.push((from.into(), to.into()));
        self
    }

    /// Records that this statement creates `what`.
    pub fn creating(mut self, what: Created) -> Self {
        self.creates.push(what);
        self
    }

    /// Records that this statement drops `what`.
    pub fn releasing(mut self, what: Released) -> Self {
        self.releases.push(what);
        self
    }

    pub fn own_batch(mut self) -> Self {
        self.own_batch = true;
        self
    }

    pub fn non_transactional(mut self) -> Self {
        self.transactional = false;
        self
    }
}

/// A question asked of the data before a plan runs (SPEC §7.5).
///
/// # Why these are derived rather than written
///
/// The differ's output is a typed `ChangeSet`, so the tool already knows how
/// each change can fail. Atlas asks users to hand-write pre-migration checks;
/// here the change *is* the specification of its own failure mode, and a probe
/// nobody remembered to write is a probe that does not exist.
///
/// This does not contradict "data is not read to decide the risk class"
/// (§7.2). Classification stays static and happens offline; probes are the last
/// line of defence at apply time, where a connection is guaranteed and reading
/// the data is precisely the job.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Probe {
    /// What is being checked, in the operator's words. It becomes the error
    /// message when the count is non-zero, so it has to name the object.
    pub description: String,

    /// Returns exactly one row with one integer column: how many rows would
    /// break. Zero means the change is safe to run on today's data.
    pub sql: String,

    /// The query itself failing is the finding. A probe the engine cannot run
    /// is ordinarily unchecked, because a predicate may spell a name the plan
    /// renames; a recorded conversion's expression is evaluated over every
    /// row, and an error there is a row it cannot convert (#2331).
    pub refuses_when_it_fails: bool,

    /// Asked by pouring the rows into an empty copy instead of by `sql`
    /// (ADR-0021). `sql` then only describes it, for messages and tests.
    pub pour: Option<Box<Pour>>,
}

impl Probe {
    pub fn new(description: impl Into<String>, sql: impl Into<String>) -> Self {
        Self {
            description: description.into(),
            sql: sql.into(),
            refuses_when_it_fails: false,
            pour: None,
        }
    }

    #[must_use]
    pub fn refusing_when_it_fails(mut self) -> Self {
        self.refuses_when_it_fails = true;
        self
    }

    /// A question the engine answers by converting the rows itself.
    pub fn poured(description: impl Into<String>, pour: Pour) -> Self {
        Self {
            description: description.into(),
            sql: pour.shown(),
            refuses_when_it_fails: true,
            pour: Some(Box::new(pour)),
        }
    }
}

/// Rows poured into an empty copy under a read-only transaction, so that the
/// engine, not a predicate written here, says which values a change refuses
/// (ADR-0021).
///
/// The runner opens `framing`, reads `batches`, and for each batch runs
/// `before`, then `rows` with the batch's two bounds as parameters, then each
/// of `counts`, then `after`, and closes `framing` with its rollback. Every
/// statement is the engine's own spelling: the runner adds none.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pour {
    /// A transaction that keeps one snapshot across the batches, so that no
    /// row moves out of one batch and into another unread.
    pub framing: TransactionFraming,
    /// One row per batch: its first bound, its end, and a reason that is NULL
    /// unless the question cannot be asked at all. A reason makes the probe
    /// unchecked before any copy is made.
    pub batches: String,
    /// Opens the batch and builds the copy. Evaluates no expression of the
    /// plan, and ends by making the transaction read-only.
    pub before: Vec<String>,
    /// Pours one batch: two parameters, the bounds a row of `batches` gave.
    pub rows: String,
    /// Run on the poured copy after `rows` and before `counts`: the rows the
    /// plan itself writes first. A failure is never the data's refusal.
    pub then: Vec<String>,
    /// Asked of the poured copy, each returning one integer; summed over the
    /// batches.
    pub counts: Vec<Probe>,
    /// Drops the copy and closes the batch, so the next starts with nothing.
    pub after: Vec<String>,
    /// The error codes of `rows` that are a value the change refuses, by
    /// prefix. Any other failure leaves the question unchecked: a copy the
    /// role may not make, or a write the read-only transaction stopped, is no
    /// answer about the data.
    pub refusing: &'static [&'static str],
}

impl Pour {
    /// The statements of one batch, in order, as one text.
    fn shown(&self) -> String {
        let mut lines = vec![self.batches.clone()];
        lines.extend(self.before.iter().cloned());
        lines.push(self.rows.clone());
        lines.extend(self.then.iter().cloned());
        lines.extend(self.counts.iter().map(|c| c.sql.clone()));
        lines.extend(self.after.iter().cloned());
        lines.join("\n")
    }

    /// Whether `code`, from pouring the rows, is the data's refusal.
    pub fn refuses(&self, code: &str) -> bool {
        self.refusing.iter().any(|prefix| code.starts_with(prefix))
    }
}

/// Executable questions and deliberately unasked questions stay distinct.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Preflight {
    pub probes: Vec<Probe>,
    pub unchecked: Vec<Unchecked>,
    /// Questions only an apply can put to the engine, by description: what one
    /// reads has to be asked first, in a transaction that is not read-only
    /// (ADR-0021, DEC-3442.4).
    pub at_apply: Vec<String>,
    /// A step that rebuilds a type changes what its column may hold, or asks
    /// something of its rows. It decides whether planning against the database
    /// runs these probes too, so that only the dialect says where rows are
    /// asked about (DEC-3442.6).
    pub rebuild_asks: bool,
}

/// Facts about a plan read from the engine at apply, which a probe may rely
/// on. A missing fact grants nothing: the question that needs it is left.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ApplyFacts {
    /// Columns whose recorded conversion, obtained from the vetted bound
    /// expression, gives the same value each time it is evaluated.
    pub immutable: std::collections::BTreeSet<pbps_model::ColumnRef>,
    /// What the expression a step introduces reads, keyed by the step's
    /// position in the plan. `Err` is why the engine could not say.
    pub reads: BTreeMap<usize, Result<ReadSet, String>>,
    /// The project's `max_preflight_copy_mb`: the most a copy made to compare
    /// rows with each other may take. `None` is the dialect's default.
    pub copy_bound_mb: Option<u32>,
}

/// What an expression reads and reaches, as the engine bound it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReadSet {
    /// By the names they have at the step that introduces the expression.
    pub columns: std::collections::BTreeSet<pbps_model::ColumnName>,
    /// The enum types it reaches, through a column or a type it names, by
    /// schema and name.
    pub enums: std::collections::BTreeSet<(String, String)>,
    /// The types it reaches without a column: those it names, and what they
    /// hold.
    pub named: std::collections::BTreeSet<(String, String)>,
    /// Its answer may depend on more than the row: code the engine does not
    /// hold to be immutable, or a domain's checks.
    pub impure: bool,
    /// It reads the whole row or a system column, which no copy holds.
    pub beyond: bool,
}

/// A check whose answer cannot be obtained before the plan runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unchecked {
    pub description: String,
    pub reason: String,
}

impl Unchecked {
    pub fn for_change(change: &Change, reason: impl Into<String>) -> Self {
        let description = match change {
            Change::Partition(PartitionChange::RebuildPartitionedTable(_))
            | Change::Index(IndexChange::BuildPartitionedIndex(_))
            | Change::Partition(PartitionChange::CopyTableRows(_))
            | Change::Partition(PartitionChange::AnalyzeTableTree(_)) => {
                pbps_model::escape::Escaped(&change.subject()).to_string()
            }
            Change::Constraint(ConstraintChange::AddCheck { table, name, .. }) => {
                format!(
                    "new check {name} on {table}",
                    table = table.shown(),
                    name = name.shown(),
                )
            }
            Change::Constraint(ConstraintChange::AddUnique { table, name, .. }) => {
                format!(
                    "new unique constraint {name} on {table}",
                    table = table.shown(),
                    name = name.shown(),
                )
            }
            Change::Constraint(ConstraintChange::SetExclusion { table, name, .. }) => {
                format!(
                    "exclusion constraint {name} on {table}",
                    table = table.shown(),
                    name = name.shown(),
                )
            }
            Change::Constraint(ConstraintChange::AddForeignKey { table, name, .. }) => {
                format!(
                    "new foreign key {name} on {table}",
                    table = table.shown(),
                    name = name.shown(),
                )
            }
            Change::Index(IndexChange::AddIndex { table, name, .. }) => {
                format!(
                    "new unique index {name} on {table}",
                    table = table.shown(),
                    name = name.shown(),
                )
            }
            Change::Constraint(ConstraintChange::SetPrimaryKey { table, to, .. }) => format!(
                "new primary key {} on {table}",
                to.as_ref()
                    .and_then(|key| key.name.as_ref().map(|n| n.shown().to_string()))
                    .unwrap_or_else(|| "(unnamed)".to_owned()),
                table = table.shown()
            ),
            Change::Column(ColumnChange::AddColumn { table, name, .. }) => {
                format!("new NOT NULL column {}", table.column(name).shown())
            }
            Change::Policy(_) => pbps_model::escape::Escaped(&change.subject()).to_string(),
            Change::TableProperty(TablePropertyChange::SetReplicaIdentity { table, .. }) => {
                format!("replica identity of {table}", table = table.shown())
            }
            Change::TableProperty(TablePropertyChange::SetStorageParameters { table, .. }) => {
                format!("storage parameters of {table}", table = table.shown())
            }
            Change::TableProperty(TablePropertyChange::SetTablePersistence { table, .. }) => {
                format!("persistence of {table}", table = table.shown())
            }
            Change::Index(IndexChange::SetIndexStorageParameters { table, .. }) => {
                format!("index storage parameters on {table}", table = table.shown())
            }
            Change::Column(ColumnChange::AlterColumnNullability { column, .. }) => {
                format!("NOT NULL column {column}", column = column.shown())
            }
            Change::Partition(PartitionChange::SetPartitionNotNull { table, column, .. }) => {
                format!(
                    "NOT NULL column {} on the partition",
                    table.column(column).shown()
                )
            }
            Change::Column(ColumnChange::AddComputedColumn { table, name, .. }) => {
                format!("new computed column {}", table.column(name).shown())
            }
            Change::Column(ColumnChange::AlterColumnType { column, .. }) => {
                format!("type conversion of {column}", column = column.shown())
            }
            Change::Column(ColumnChange::AlterColumnExpression { column, .. }) => {
                format!(
                    "recomputed generated column {column}",
                    column = column.shown()
                )
            }
            Change::Column(ColumnChange::AlterColumnNumbering { column, .. }) => {
                format!("numbering source of {column}", column = column.shown())
            }
            Change::Row(RowChange::DeleteRow { table, key, .. }) => {
                format!(
                    "references to row {key} in {table}",
                    table = table.shown(),
                    key = pbps_model::escape::Escaped(&key.to_string())
                )
            }
            Change::Partition(PartitionChange::DetachPartition { table, parent, .. }) => {
                format!(
                    "references to the partition {table}, detached from {parent}",
                    table = table.shown(),
                    parent = parent.shown()
                )
            }
            Change::Partition(PartitionChange::AttachPartition { table, parent, .. }) => {
                format!(
                    "rows of {table} outside the range it takes under {parent}",
                    table = table.shown(),
                    parent = parent.shown()
                )
            }
            Change::Table(_)
            | Change::Column(ColumnChange::DropColumn { .. })
            | Change::Column(ColumnChange::RenameColumn { .. })
            | Change::Column(ColumnChange::AlterColumnDefault { .. })
            | Change::Partition(PartitionChange::SetPartitionDefault { .. })
            | Change::Column(ColumnChange::DropComputedColumn { .. })
            | Change::Column(ColumnChange::SetColumnDeprecated { .. })
            | Change::TableProperty(TablePropertyChange::SetComment { .. })
            | Change::Constraint(ConstraintChange::DropUnique { .. })
            | Change::Constraint(ConstraintChange::DropForeignKey { .. })
            | Change::Constraint(ConstraintChange::DropCheck { .. })
            | Change::Index(IndexChange::DropIndex { .. })
            | Change::Row(RowChange::InsertRow { .. })
            | Change::Row(RowChange::UpdateRow { .. })
            | Change::Row(RowChange::SetDataMode { .. })
            | Change::Row(RowChange::SetEnsureKeys { .. })
            | Change::Module(_)
            | Change::TypeValue(_)
            | Change::Role(_)
            | Change::Type(_)
            | Change::Search(_)
            | Change::Extension(_)
            | Change::Permission(_) => pbps_model::escape::Escaped(&change.subject()).to_string(),
        };
        Self::new(description, reason)
    }

    pub fn new(description: impl Into<String>, reason: impl Into<String>) -> Self {
        Self {
            description: description.into(),
            reason: reason.into(),
        }
    }
}

/// What the shared definition scanner has to know about one engine's lexis.
///
/// Not a table of delimiters. Two of the three failures ADR-0011 Amendment 2
/// measured were **termination rules** — where a region ends, not where it
/// begins — and a table of delimiters alone would have fixed only the third
/// (DECISIONS 226).
///
/// What is *not* a field here is as deliberate as what is. A `'…'` string
/// closed by a doubled quote, `--` running to the end of its line, and
/// `/*…*/` that **nests** are shared because both engines were measured and
/// both answered the same — `SELECT /* a /* b */ c */ 1` returns `1` on either.
/// A field no implementation varies is a field nobody maintains, and the
/// abstraction worth having is the one two implementations draw (ADR-0014).
#[derive(Clone, Copy, Debug)]
pub struct Lexicon {
    /// Whether definition layout is limited to ASCII whitespace. PostgreSQL
    /// keeps every non-ASCII byte in an identifier; SQL Server accepts Unicode
    /// White_Space as token separators (measured in DECISIONS 475).
    pub whitespace_is_ascii: bool,

    /// Every opener of a quoted identifier, with the character that closes it.
    ///
    /// This is where the two engines part company over a character they both
    /// use: `[` is SQL Server's identifier quote and PostgreSQL's array
    /// subscript. Read as a quote where it is a subscript, a reindent inside
    /// `a[1 + 2]` reads as a changed module; read as code where it is a quote,
    /// the spacing in `[a  b]` — which is part of a name — is folded away.
    pub quoted_identifiers: &'static [(char, char)],

    /// Whether `E'…'` is an escape string, in which a backslash escapes the
    /// character after it, so `\'` does **not** close the literal.
    ///
    /// Specific to `E'…'` because `standard_conforming_strings` is `on` by
    /// default: in a plain literal the backslash is literal and the quote that
    /// follows it does close the string.
    pub escape_strings: bool,

    /// Whether `$tag$…$tag$` is a string literal — closed only by its own tag,
    /// with no escape sequences inside it at all.
    pub dollar_quoted_strings: bool,

    /// The prefixes a string literal may carry, lower-cased and longest
    /// first: part of the literal's token, not a name before it.
    ///
    /// **Measured** on PostgreSQL 18.6, `N'x'`, `B'101'`, `X'1F'`,
    /// `U&'d\0061ta'` and `E'y'` are all literals, while `note'x'` is the
    /// type `note` applied to a string — so only these spellings are blanked
    /// with the literal, and only where nothing continues an identifier
    /// before them. Left as code, the `E` of an escape string matched a
    /// module named `e` and drew an edge that was not there (DECISIONS 315).
    pub string_prefixes: &'static [&'static str],

    /// Whether a character continues an unquoted identifier once one has
    /// started — where a word ends, for every scan that looks for one.
    ///
    /// PostgreSQL's rule admits every non-ASCII byte, so a non-breaking space
    /// is a name byte and `x\u{a0}y` one alias; SQL Server's is Unicode's
    /// alphanumerics plus four symbols (DECISIONS 313, 315).
    pub identifier_continues: fn(char) -> bool,

    /// Whether a lower-cased word can **never** stand unquoted as a name on
    /// this engine — a reserved keyword, in the engine's own sense of the
    /// word, which is narrower than "keyword".
    ///
    /// The name scans read a bare word as a possible reference to a module of
    /// that name; a word the engine refuses as a bare name is not one, and
    /// reading it as one drew an edge from every view to a view named
    /// `select`. **Measured** (DECISIONS 316): on PostgreSQL `FROM select`
    /// is a syntax error while `FROM "select"`, `FROM app.select` and `FROM
    /// user` are accepted, so the word is reserved only where no bare
    /// position takes it; on SQL Server none of the documented reserved words
    /// stands unbracketed.
    pub reserved: fn(&str) -> bool,

    /// Whether `U&"…"`, with an optional `UESCAPE 'x'` after it, is a
    /// Unicode-escaped identifier — a spelling of the name it decodes to,
    /// which is what the name scans have to see. **Measured** on PostgreSQL
    /// 18.6, `SELECT * FROM dq.U&"\007a"` and `FROM U&"dq".U&"!007a" UESCAPE
    /// '!'` both select from `dq.z`; read as the spelling on the page, the
    /// scan found no `z` in either and created the view first (DECISIONS
    /// 315).
    pub unicode_identifiers: bool,
}

/// Standard SQL's identifier rule: letters, digits and `_`.
fn ansi_identifier_continues(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// The answer of a lexis that reserves nothing: every bare word may be a
/// name. The shared scanner's rule, and the honest one for a dialect that has
/// not measured its engine's.
pub fn never_reserved(_: &str) -> bool {
    false
}

/// What an engine's lexis finds in a declared check or filter expression.
///
/// Three answers rather than a bool, because the third is the one a bool hides:
/// text that ends inside a block comment holds *unknown*, not *nothing*, and a
/// validator that refused it as empty would name a cause the engine disagrees
/// with (DECISIONS 504).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Expression {
    /// Nothing the engine would parse: this engine's whitespace, and comments
    /// that close. Measured, the engine refuses this as a syntax error.
    Absent,
    /// At least one token — including a literal or a quoted identifier, either
    /// of which can be a whole valid expression on its own.
    Present,
    /// The text ends inside a block comment that never closes, so what it
    /// holds cannot be read. The engine has its own name for this one.
    Unreadable,
}

impl Lexicon {
    /// Standard SQL and nothing past it: `"` quotes an identifier and `'`
    /// quotes a string. The honest description for a dialect that is not any
    /// real database.
    pub const ANSI: Self = Self {
        whitespace_is_ascii: false,
        quoted_identifiers: &[('"', '"')],
        escape_strings: false,
        dollar_quoted_strings: false,
        string_prefixes: &["n"],
        identifier_continues: ansi_identifier_continues,
        reserved: never_reserved,
        unicode_identifiers: true,
    };

    /// The comparison form of a module definition, for the dialect this
    /// describes. See [`Dialect::normalize_definition`], which is this with the
    /// engine's own lexis already supplied.
    pub fn normalize_definition(&self, definition: &str) -> String {
        // What the scanner is in the middle of. Layout is only layout in
        // `Code`: inside a literal or a quoted identifier the spacing is data,
        // and after `--` the *line ending* is what stops the comment, so
        // collapsing it would splice the next line into the comment and make
        // two bodies that run differently compare equal.
        enum At {
            Code,
            /// A quoted identifier, or a plain `'…'` string. A doubled closer
            /// needs no special case: the first one closes the region and the
            /// second opens it again, and everything between them is copied
            /// either way.
            Quoted {
                close: char,
            },
            /// An `E'…'` string, in which a backslash escapes the character
            /// after it. The doubled quote *does* need a special case here:
            /// leaving and re-entering through `Code` would come back as a
            /// plain `Quoted`, and a backslash in the second half would then
            /// close the literal early.
            Escape {
                after_backslash: bool,
            },
            /// A `$tag$…$tag$` string. `open` and `len` locate the opening tag
            /// in the input, and `pushed` counts the bytes written since it, so
            /// that the opener cannot close the region it opened.
            Dollar {
                open: usize,
                len: usize,
                pushed: usize,
            },
            Line,
            /// Block comments nest, in T-SQL and in PostgreSQL alike —
            /// measured, `SELECT /* a /* b */ c */ 1` returns 1 on both —
            /// so `depth` counts the unmatched openers. `seen` counts the
            /// non-space characters since the last opener, so that an opener's
            /// own `*` cannot also close it (`/*/`).
            Block {
                depth: usize,
                seen: usize,
            },
        }

        let mut out = String::with_capacity(definition.len());
        let mut in_space = false;
        let mut at = At::Code;
        // The one thing a `char_indices` loop cannot do is consume more than
        // one character: an opening `$tag$` and a doubled quote both do.
        let mut consumed_to = 0usize;
        let text = definition.trim_matches(|ch| self.is_definition_whitespace(ch));
        let bytes = text.as_bytes();
        // An `E'…'` just closed, with only layout or a line comment since: a
        // `'` now continues it, and the `E` carries to the continuation —
        // measured, `E'a' ⏎ 'b\'c'` is `ab'c` (#539). Read as a plain
        // string, the escaped quote closed it and the rest collapsed as code.
        let mut escape_continues = false;
        // And the gap since has held a line break, which the continuation
        // needs: on one line, `E'a' 'b'` is a syntax error, not one literal.
        let mut gap_breaks = false;

        for (i, ch) in text.char_indices() {
            if i < consumed_to {
                continue;
            }
            match at {
                At::Quoted { close } => {
                    if ch == close {
                        at = At::Code;
                    }
                    out.push(ch);
                }
                At::Escape { after_backslash } => {
                    out.push(ch);
                    at = if after_backslash {
                        // Whatever it was, the backslash has already spoken for
                        // it — including a `\\`, whose second half must not
                        // escape the quote that may follow it.
                        At::Escape {
                            after_backslash: false,
                        }
                    } else if ch == '\\' {
                        At::Escape {
                            after_backslash: true,
                        }
                    } else if ch == '\'' {
                        if bytes.get(i + 1) == Some(&b'\'') {
                            out.push('\'');
                            consumed_to = i + 2;
                            At::Escape {
                                after_backslash: false,
                            }
                        } else {
                            escape_continues = true;
                            gap_breaks = false;
                            At::Code
                        }
                    } else {
                        At::Escape {
                            after_backslash: false,
                        }
                    };
                }
                At::Dollar { open, len, pushed } => {
                    out.push(ch);
                    let pushed = pushed + ch.len_utf8();
                    at = if pushed >= len && out.ends_with(&text[open..open + len]) {
                        At::Code
                    } else {
                        At::Dollar { open, len, pushed }
                    };
                }
                At::Line => {
                    if matches!(ch, '\r' | '\n') {
                        // The newline is the comment's terminator, so it is
                        // structure. Canonicalize CR as LF; a following LF
                        // is ordinary Code whitespace, not another terminator.
                        while out.ends_with(' ') {
                            out.pop();
                        }
                        out.push('\n');
                        at = At::Code;
                        in_space = false;
                    } else if ch.is_whitespace() {
                        in_space = true;
                    } else {
                        if in_space {
                            out.push(' ');
                        }
                        in_space = false;
                        out.push(ch);
                    }
                }
                At::Block { depth, seen } => {
                    // Nothing inside a block comment is structure, so its layout
                    // collapses like code — but the comment ends only at the
                    // `*/` that matches its opener. Leaving at the first `*/`
                    // read the rest of an outer comment as code: an apostrophe
                    // in it opened a literal that was not there, and the
                    // spacing inside the real literal after it was folded as
                    // layout, so two bodies returning different strings
                    // compared equal (ADR-0011, Amendment 2).
                    if ch.is_whitespace() {
                        in_space = true;
                    } else {
                        if in_space {
                            out.push(' ');
                        }
                        in_space = false;
                        out.push(ch);
                        let next = bytes.get(i + ch.len_utf8()).copied();
                        at = if ch == '/' && seen >= 2 && out.ends_with("*/") {
                            if depth == 1 {
                                At::Code
                            } else {
                                At::Block {
                                    depth: depth - 1,
                                    seen: 2,
                                }
                            }
                        } else if ch == '/' && next == Some(b'*') {
                            At::Block {
                                depth: depth + 1,
                                seen: 0,
                            }
                        } else {
                            At::Block {
                                depth,
                                seen: seen + 1,
                            }
                        };
                    }
                }
                At::Code => {
                    if self.is_definition_whitespace(ch) {
                        in_space = true;
                        gap_breaks |= matches!(ch, '\r' | '\n');
                        continue;
                    }
                    if in_space && !out.is_empty() && !out.ends_with('\n') {
                        out.push(' ');
                    }
                    in_space = false;
                    let armed = std::mem::take(&mut escape_continues);
                    let continues = armed && gap_breaks;
                    // A `$` opens a literal only when it opens a *tag*. On an
                    // engine without dollar quoting, and on one where the run
                    // of characters after the `$` is not a tag, it is ordinary
                    // code — which is what keeps SQL Server's `$` identifiers
                    // and money literals reading as code here.
                    if self.dollar_quoted_strings
                        && ch == '$'
                        && !continues_identifier(text, i)
                        && let Some(len) = dollar_tag(&text[i..])
                    {
                        out.push_str(&text[i..i + len]);
                        consumed_to = i + len;
                        at = At::Dollar {
                            open: i,
                            len,
                            pushed: 0,
                        };
                        continue;
                    }
                    let next = bytes.get(i + ch.len_utf8()).copied();
                    at = if ch == '-' && next == Some(b'-') {
                        // A line comment ends at a line break, so it is one.
                        escape_continues = armed;
                        gap_breaks = true;
                        At::Line
                    } else if ch == '/' && next == Some(b'*') {
                        At::Block { depth: 1, seen: 0 }
                    } else if ch == '\'' {
                        if self.escape_strings && (continues || opens_escape_string(text, i)) {
                            At::Escape {
                                after_backslash: false,
                            }
                        } else {
                            At::Quoted { close: '\'' }
                        }
                    } else if let Some(&(_, close)) = self
                        .quoted_identifiers
                        .iter()
                        .find(|&&(open, _)| open == ch)
                    {
                        At::Quoted { close }
                    } else {
                        At::Code
                    };
                    out.push(ch);
                }
            }
        }
        out
    }

    fn is_definition_whitespace(&self, ch: char) -> bool {
        // Both measured engines accept vertical tab. is_ascii_whitespace
        // omits it, so intersect Unicode's class with ASCII instead (475).
        ch.is_whitespace() && (!self.whitespace_is_ascii || ch.is_ascii())
    }
}

impl Lexicon {
    /// Whether a declared expression holds anything this engine would parse.
    ///
    /// The question a declaration validator asks about a check constraint or
    /// an index filter. It is not `trim`: **measured** on PostgreSQL 18.6, of
    /// the Unicode White_Space characters only the six ASCII separators
    /// separate tokens — `CHECK ( )` with space, tab, LF, **vertical tab**, FF
    /// or CR between the parentheses is `syntax error at or near ")"`, while
    /// every non-ASCII member names a column (`column " " does not exist`),
    /// so a non-breaking space is a legal unquoted expression (DECISIONS 452).
    /// Rust's `trim_ascii` is the wrong set by exactly one character: its
    /// ASCII-whitespace class omits the vertical tab (issue #480).
    ///
    /// **Comments are layout too**, and they are not whitespace bytes. Measured
    /// on the same server, `CHECK (/* x */)`, `CHECK (-- x\n)`, the nesting
    /// form `/* a /* b */ c */` and any mixture of them with whitespace are
    /// each the same `syntax error at or near ")"`, for a check constraint and
    /// a partial index's `WHERE` alike (issue #482).
    ///
    /// # Why this does not lex the literals
    ///
    /// It never needs to. A literal, a quoted identifier and a dollar-quoted
    /// body are all *content*: the moment one opens, the answer is
    /// [`Expression::Present`] and the scan is over — so there is no literal
    /// to skip, and no second lexis to drift from [`code_only`]'s. That is
    /// what keeps this short enough to be obviously right, and it is why the
    /// `--` inside `'-- not a comment'` cannot be read as a comment: the
    /// scan stopped at the quote. Measured, that literal is a valid
    /// expression the engine refuses on *type* grounds
    /// (`invalid input syntax for type boolean`), not on syntax, and
    /// `CHECK ('true')` is accepted outright — so blanking literals the way
    /// [`code_only`] does would refuse a valid declaration.
    ///
    /// [`code_only`]: Lexicon::code_only
    pub fn expression_in(&self, text: &str) -> Expression {
        let bytes = text.as_bytes();
        let mut i = 0;
        while let Some(ch) = text[i..].chars().next() {
            if self.is_definition_whitespace(ch) {
                i += ch.len_utf8();
                continue;
            }
            if ch == '-' && bytes.get(i + 1) == Some(&b'-') {
                // To the end of its line, or to the end of the text where
                // there is no line left to end.
                i = text[i..].find(['\n', '\r']).map_or(text.len(), |at| i + at);
                continue;
            }
            if ch == '/' && bytes.get(i + 1) == Some(&b'*') {
                match closing_block_comment(text, i) {
                    Some(end) => i = end,
                    // Absent, empty and unreadable are three different things.
                    // Measured, the engine calls this `unterminated /* comment`
                    // rather than a missing expression, and saying "empty" here
                    // would name the wrong cause for text nobody can read.
                    None => return Expression::Unreadable,
                }
                continue;
            }
            return Expression::Present;
        }
        Expression::Absent
    }

    /// The definition with everything that is not code blanked out, by this
    /// engine's lexis.
    ///
    /// String literals and both comment forms are replaced by spaces,
    /// character for character, so line structure and offsets survive; a
    /// quoted identifier is passed through, because it is a name and a name
    /// is what the callers look for. The reader is the dependency scan
    /// (`creation_order`), and it used to lex every engine with one engine's
    /// rules: **measured**, `CREATE VIEW es.b AS SELECT E'x\' , es.a' AS s`
    /// is one literal to PostgreSQL, and the shared scanner closed it at the
    /// `\'`, read `, es.a` as code, and invented an edge from `b` to `a`.
    /// With `a` selecting from `b`, that edge closed a cycle, the two were
    /// emitted in name order, and `CREATE VIEW es.a` failed inside the plan's
    /// own transaction (DECISIONS 315).
    ///
    /// On the engine with dollar quoting, a routine's body can also be a
    /// plain single-quoted string. The body after `AS` at depth zero is lexed
    /// as code, with doubled quotes decoded first for the single-quoted form;
    /// its own literals still contain data. This is the one place this scan and
    /// [`normalize_definition`] part company on purpose.
    ///
    /// [`normalize_definition`]: Lexicon::normalize_definition
    pub fn code_only(&self, definition: &str) -> String {
        // LANGUAGE may follow AS. Inspect the header with every string blanked
        // first, so body text cannot masquerade as a language clause. Native
        // routines store library/symbol names in AS, not SQL source to scan.
        let native = self.dollar_quoted_strings
            && self.has_native_language(definition, &self.code_only_inner(definition, false));
        self.code_only_inner(definition, !native)
    }

    /// `definition` with every string literal and comment blanked, byte for
    /// byte, and its quoted identifiers kept: a routine's header with a
    /// string body out of the way, at the original's offsets, so that a
    /// clause found in it can be read from `definition` itself.
    #[must_use]
    pub fn header(&self, definition: &str) -> String {
        self.code_only_inner(definition, false)
    }

    /// Whether `text` may name `name`: some identifier in its code, bare or
    /// delimited, is `name` under the identifier fold. Whole identifiers are
    /// compared, never substrings, so a longer delimited name that contains
    /// `name` between spaces is another name (#2436); a delimited name's
    /// doubled closer is one character of it (#1174 review). The scan behind
    /// [`Dialect::may_name`].
    #[must_use]
    pub fn names(&self, text: &str, name: &str) -> bool {
        if name.is_empty() {
            return false;
        }
        let wanted = identifier_fold(name);
        self.name_tokens(text, identifier_fold)
            .iter()
            .any(|token| matches!(token, CodeToken::Name(found, _) if *found == wanted))
    }

    /// Whether `text` names `name` exactly: a bare or delimited identifier
    /// of that very spelling, with words ending where this engine's own rule
    /// says. For a reader of a stored definition, which is the engine's
    /// spelling already; [`names`](Lexicon::names) is the over-approximation
    /// for declarations a person wrote (#2436).
    #[must_use]
    pub fn names_exactly(&self, text: &str, name: &str) -> bool {
        !name.is_empty()
            && code_tokens(
                &self.code_only(text),
                self.quoted_identifiers,
                self.identifier_continues,
            )
            .iter()
            .any(|token| matches!(token, CodeToken::Name(found, _) if found == name))
    }

    /// Whether `text` may name `schema.name`: the two identifiers with a dot
    /// between them, compared whole after `fold`. Whitespace and comments
    /// around the dot do not matter, a third part before it does not either
    /// (`db.dbo.f`), and neither identifier may be part of a longer one.
    fn names_qualified(
        &self,
        text: &str,
        schema: &str,
        name: &str,
        fold: fn(&str) -> String,
    ) -> bool {
        let (schema, name) = (fold(schema), fold(name));
        self.name_tokens(text, fold).windows(3).any(|w| match w {
            [CodeToken::Name(a, _), CodeToken::Dot, CodeToken::Name(b, _)] => {
                *a == schema && *b == name
            }
            _ => false,
        })
    }

    /// The identifiers and dots of `text`'s code, each name folded.
    ///
    /// Words end where [`continues_ident`] says, not where the engine's own
    /// rule does: SQL Server reads `@amount` as a variable and `#t` as a
    /// temporary table, and the scan has always counted the `amount` in the
    /// first (a false yes costs a second plan, DEC-1316.1).
    fn name_tokens(&self, text: &str, fold: fn(&str) -> String) -> Vec<CodeToken> {
        let mut tokens = code_tokens(
            &self.code_only(text),
            self.quoted_identifiers,
            continues_ident,
        );
        for token in &mut tokens {
            if let CodeToken::Name(name, _) = token {
                *name = fold(name);
            }
        }
        tokens
    }

    /// Whether code parentheses stay inside one expression (DEC-2400.1).
    /// This is a boundary check, not SQL validation: the engine still binds it.
    #[must_use]
    pub fn parentheses_balanced(&self, expression: &str) -> bool {
        let code = self.header(expression);
        let mut chars = code.chars().peekable();
        let mut depth = 0usize;
        let mut quoted = None;
        while let Some(ch) = chars.next() {
            if let Some(close) = quoted {
                if ch == close {
                    if chars.peek() == Some(&close) {
                        chars.next();
                    } else {
                        quoted = None;
                    }
                }
            } else if let Some((_, close)) =
                self.quoted_identifiers.iter().find(|(open, _)| *open == ch)
            {
                quoted = Some(*close);
            } else {
                match ch {
                    '(' => depth += 1,
                    ')' => match depth.checked_sub(1) {
                        Some(next) => depth = next,
                        None => return false,
                    },
                    _ => {}
                }
            }
        }
        depth == 0
    }

    /// The contents of every string literal in `text`, decoded: `'…'`,
    /// `E'…'`, `U&'…'` with its `UESCAPE`, a continued literal, and on an
    /// engine with dollar quoting `$tag$…$tag$`. Comments and quoted
    /// identifiers are skipped, a `U&"…"` one with its `UESCAPE` clause, so a
    /// word in any of them is no literal's.
    ///
    /// For a scan that has to read what a literal *names*: an OID-alias type
    /// resolves one to a function, `'app.f(integer)'::regprocedure`
    /// (DEC-1364.1). An unterminated literal ends the scan.
    #[must_use]
    pub fn string_literals(&self, text: &str) -> Vec<String> {
        let mut out = Vec::new();
        self.scan_string_literals(text, |_, contents| out.push(contents));
        out
    }

    /// Complete literal spans, including prefixes, continuations and UESCAPE.
    /// Uses the same reader as `string_literals`; comments and identifiers do
    /// not contribute spans. B/X/N prefixes are included, not reclassified.
    #[must_use]
    pub fn string_literal_spans(&self, text: &str) -> Vec<std::ops::Range<usize>> {
        let mut out = Vec::new();
        self.scan_string_literals(text, |span, _| out.push(span));
        out
    }

    fn scan_string_literals(
        &self,
        text: &str,
        mut emit: impl FnMut(std::ops::Range<usize>, String),
    ) {
        let bytes = text.as_bytes();
        let mut i = 0;
        while i < text.len() {
            let rest = &text[i..];
            let Some(ch) = rest.chars().next() else {
                break;
            };
            let after_name = continues_identifier(text, i);
            if rest.starts_with("--") {
                i += rest.find(['\n', '\r']).unwrap_or(rest.len());
            } else if rest.starts_with("/*") {
                let mut depth = 0usize;
                let mut j = i;
                while j < text.len() {
                    if text[j..].starts_with("/*") {
                        depth += 1;
                        j += 2;
                    } else if text[j..].starts_with("*/") {
                        depth -= 1;
                        j += 2;
                        if depth == 0 {
                            break;
                        }
                    } else {
                        j += text[j..].chars().next().map_or(1, char::len_utf8);
                    }
                }
                i = j;
            } else if ch == '"' {
                // A quoted identifier, `""` a quote inside it.
                let mut j = i + 1;
                while j < text.len() {
                    if bytes[j] == b'"' {
                        if bytes.get(j + 1) == Some(&b'"') {
                            j += 2;
                            continue;
                        }
                        j += 1;
                        break;
                    }
                    j += text[j..].chars().next().map_or(1, char::len_utf8);
                }
                // A `U&"…"` identifier's `UESCAPE 'x'` belongs to the name,
                // as `code_only` reads it: its operand is no literal of the
                // expression's.
                let unicode = i >= 2
                    && text[..i].to_ascii_lowercase().ends_with("u&")
                    && !continues_identifier(text, i - 2);
                if unicode && let Some(n) = uescape_clause_len(&text[j..]) {
                    j += n;
                }
                i = j;
            } else if self.dollar_quoted_strings
                && ch == '$'
                && !after_name
                && dollar_tag(rest).is_some()
            {
                let Some(literal) = sql_string(text, i) else {
                    break;
                };
                emit(i..literal.end, literal.contents);
                i = literal.end;
            } else if let Some(start) = literal_start(rest)
                && (start == '\'' || !after_name)
            {
                // A prefix is one only as a token of its own: `note'x'` is a
                // name and a plain literal. `E'` and `U&'` are decoded by
                // their own rules; `N'`, `B'` and `X'` hold their contents as
                // a plain literal does.
                let at = if matches!(start, 'e' | 'u') {
                    i
                } else {
                    i + rest.find('\'').unwrap_or(0)
                };
                let Some(literal) = sql_string(text, at) else {
                    break;
                };
                emit(i..literal.end, literal.contents);
                i = literal.end;
            } else {
                i += ch.len_utf8();
            }
        }
    }

    /// The routine header's language, decoded independently of its body and
    /// parameter defaults. Quoted names and SQL string spellings are supported.
    pub fn routine_language(&self, definition: &str) -> Option<String> {
        self.routine_language_in(definition, &self.header(definition))
    }

    /// The AS string body's original byte range, excluding parameter defaults
    /// and clauses after the body. The blanked header supplies token boundaries;
    /// the existing string reader supplies the complete literal's extent.
    #[must_use]
    pub fn routine_body(&self, definition: &str) -> Option<std::ops::Range<usize>> {
        let cursor = self.routine_clause_end(&self.header(definition), "as")?;
        let body = after_string_gap(&definition[cursor..]).0;
        let start = definition.len() - body.len();
        let literal = sql_string(body, 0)?;
        Some(start..start + literal.end)
    }

    fn has_native_language(&self, definition: &str, header: &str) -> bool {
        matches!(
            self.routine_language_in(definition, header).as_deref(),
            Some("c" | "internal")
        )
    }

    fn routine_language_in(&self, definition: &str, header: &str) -> Option<String> {
        let cursor = self.routine_clause_end(header, "language")?;
        let name = after_string_gap(&definition[cursor..]).0;
        let name = if let Some(literal) = sql_string(name, 0) {
            literal.contents
        } else {
            // The header already decodes Unicode identifiers and
            // pads their span, so this offset also covers U&"…".
            let name = &header[definition.len() - name.len()..];
            if name.starts_with('"') {
                quoted_identifier_len(name)
                    .map(|end| name[1..end - 1].replace("\"\"", "\""))
                    .unwrap_or_default()
            } else {
                let end = name
                    .find(|c| !(self.identifier_continues)(c))
                    .unwrap_or(name.len());
                name[..end].to_ascii_lowercase()
            }
        };
        Some(name)
    }

    fn routine_clause_end(&self, header: &str, word: &str) -> Option<usize> {
        let mut cursor = 0;
        let mut depth = 0usize;
        while cursor < header.len() {
            let rest = &header[cursor..];
            let ch = rest.chars().next().unwrap();
            if ch == '"' {
                cursor += quoted_identifier_len(rest).unwrap_or(rest.len());
            } else if (self.identifier_continues)(ch) {
                let len = rest
                    .find(|c| !(self.identifier_continues)(c))
                    .unwrap_or(rest.len());
                cursor += len;
                if depth == 0 && rest[..len].eq_ignore_ascii_case(word) {
                    return Some(cursor);
                }
            } else {
                match ch {
                    '(' => depth += 1,
                    ')' => depth = depth.saturating_sub(1),
                    _ => {}
                }
                cursor += ch.len_utf8();
            }
        }
        None
    }

    fn code_only_inner(&self, definition: &str, scan_bodies: bool) -> String {
        enum At {
            Code,
            /// Inside `'…'`: a doubled quote is a quote *inside* the
            /// literal, and the literal it resumes is the same one.
            /// `unicode` marks a `U&'…'`, which may carry a `UESCAPE 'x'`
            /// after its closing quote — and which a doubled quote must not
            /// cost it: measured, `U&'a''b' uescape '!'` is the string
            /// `a'b`, clause and all.
            Literal {
                unicode: bool,
            },
            /// Inside `E'…'`: a backslash speaks for the character after it.
            Escape {
                after_backslash: bool,
            },
            /// Inside a quoted identifier: kept. The flag marks the second
            /// delimiter of an escaped pair so it cannot also close the name.
            Ident {
                close: char,
                escaped: bool,
            },
            Line,
            Block {
                depth: usize,
                seen: usize,
            },
        }
        let mut out = String::with_capacity(definition.len());
        let bytes = definition.as_bytes();
        let mut at = At::Code;
        let mut consumed_to = 0usize;
        let mut paren_depth = 0usize;
        for (i, ch) in definition.char_indices() {
            if i < consumed_to {
                continue;
            }
            let next = bytes.get(i + ch.len_utf8()).copied();
            match at {
                At::Literal { unicode } => {
                    blank(&mut out, ch);
                    if ch == '\'' && next == Some(b'\'') {
                        // A quote inside the literal, not the end of it: the
                        // prefix it opened with is still the prefix, and its
                        // clause still follows the real closing quote.
                        blank(&mut out, '\'');
                        consumed_to = i + 2;
                    } else if ch == '\'' {
                        at = At::Code;
                        // The clause belongs to the literal it follows —
                        // measured, `U&'d!0061ta' UESCAPE '!'` is the string
                        // `data` — and left as code the word matched a module
                        // named `uescape` and drew an edge that was not there.
                        if unicode && let Some(n) = uescape_clause_len(&definition[i + 1..]) {
                            for c in definition[i + 1..i + 1 + n].chars() {
                                blank(&mut out, c);
                            }
                            consumed_to = i + 1 + n;
                        }
                    }
                }
                At::Escape { after_backslash } => {
                    at = if after_backslash {
                        At::Escape {
                            after_backslash: false,
                        }
                    } else if ch == '\\' {
                        At::Escape {
                            after_backslash: true,
                        }
                    } else if ch == '\'' {
                        if next == Some(b'\'') {
                            blank(&mut out, '\'');
                            consumed_to = i + 2;
                            At::Escape {
                                after_backslash: false,
                            }
                        } else {
                            At::Code
                        }
                    } else {
                        At::Escape {
                            after_backslash: false,
                        }
                    };
                    blank(&mut out, ch);
                }
                At::Ident { close, escaped } => {
                    at = if escaped {
                        At::Ident {
                            close,
                            escaped: false,
                        }
                    } else if ch == close {
                        if next == Some(close as u8) {
                            At::Ident {
                                close,
                                escaped: true,
                            }
                        } else {
                            At::Code
                        }
                    } else {
                        At::Ident {
                            close,
                            escaped: false,
                        }
                    };
                    out.push(ch);
                }
                At::Line => {
                    if matches!(ch, '\n' | '\r') {
                        at = At::Code;
                    }
                    blank(&mut out, ch);
                }
                At::Block { depth, seen } => {
                    at = if ch == '/' && seen >= 2 && bytes[i - 1] == b'*' {
                        if depth == 1 {
                            At::Code
                        } else {
                            At::Block {
                                depth: depth - 1,
                                seen: 2,
                            }
                        }
                    } else if ch == '/' && next == Some(b'*') {
                        At::Block {
                            depth: depth + 1,
                            seen: 0,
                        }
                    } else {
                        At::Block {
                            depth,
                            seen: seen + 1,
                        }
                    };
                    blank(&mut out, ch);
                }
                At::Code => {
                    // A `$` opens a string only where it opens a tag: `a$b$c`
                    // is one name, and `$1.00` is code (see `dollar_tag`).
                    if self.dollar_quoted_strings
                        && ch == '$'
                        && !continues_identifier(definition, i)
                        && let Some(len) = dollar_tag(&definition[i..])
                    {
                        let body = scan_bodies
                            && paren_depth == 0
                            && follows_the_word_as(&out, self.identifier_continues);
                        consumed_to = self.dollar_quoted_string(definition, i, len, body, &mut out);
                        continue;
                    }
                    match (ch, next) {
                        ('-', Some(b'-')) => {
                            at = At::Line;
                            blank(&mut out, ch);
                        }
                        ('/', Some(b'*')) => {
                            at = At::Block { depth: 1, seen: 0 };
                            blank(&mut out, ch);
                        }
                        ('\'', _) => {
                            let prefix = self.blank_string_prefix(&mut out);
                            if scan_bodies
                                && self.dollar_quoted_strings
                                && prefix.is_none_or(|p| {
                                    p.eq_ignore_ascii_case("e") || p.eq_ignore_ascii_case("u&")
                                })
                                && paren_depth == 0
                                && follows_the_word_as(&out, self.identifier_continues)
                                && let Some(end) = self.quoted_body(
                                    definition,
                                    i,
                                    prefix.map_or(0, str::len),
                                    &mut out,
                                )
                            {
                                consumed_to = end;
                                continue;
                            }
                            if self.dollar_quoted_strings
                                && let Some(literal) =
                                    sql_string(definition, i - prefix.map_or(0, str::len))
                            {
                                // A datum carries its continuations and
                                // UESCAPE clause too; none of it is source.
                                for ch in definition[i..literal.end].chars() {
                                    blank(&mut out, ch);
                                }
                                consumed_to = literal.end;
                                continue;
                            }
                            at = if self.escape_strings && opens_escape_string(definition, i) {
                                At::Escape {
                                    after_backslash: false,
                                }
                            } else {
                                At::Literal {
                                    unicode: prefix.is_some_and(|p| p.eq_ignore_ascii_case("u&")),
                                }
                            };
                            blank(&mut out, ch);
                        }
                        ('(', _) => {
                            paren_depth += 1;
                            out.push(ch);
                        }
                        (')', _) => {
                            paren_depth = paren_depth.saturating_sub(1);
                            out.push(ch);
                        }
                        _ => {
                            if ch == '"'
                                && self.unicode_identifiers
                                && let Some(end) =
                                    self.decode_unicode_identifier(definition, i, &mut out)
                            {
                                consumed_to = end;
                                continue;
                            }
                            if let Some(&(_, close)) = self
                                .quoted_identifiers
                                .iter()
                                .find(|&&(open, _)| open == ch)
                            {
                                at = At::Ident {
                                    close,
                                    escaped: false,
                                };
                            }
                            out.push(ch);
                        }
                    }
                }
            }
        }
        out
    }

    /// Where the quote at `at` closes a `U&"…"` — the `U&` already in `out`
    /// as code, as a string prefix would be — replaces the spelling with the
    /// quoted name it decodes to and returns the offset the code after it,
    /// and after its `UESCAPE 'x'` if it has one, resumes at. `None` where
    /// the quote is not that, or the text does not decode: the quote then
    /// opens an ordinary identifier, spelled as it is.
    ///
    /// The decoded name is never longer than its spelling, so the difference
    /// is padded and offsets survive; a line break inside the span is kept.
    fn decode_unicode_identifier(
        &self,
        definition: &str,
        at: usize,
        out: &mut String,
    ) -> Option<usize> {
        let n = out.len();
        if n < 2
            || !out.is_char_boundary(n - 2)
            || !out[n - 2..].eq_ignore_ascii_case("u&")
            || out[..n - 2]
                .chars()
                .next_back()
                .is_some_and(self.identifier_continues)
        {
            return None;
        }
        let close = quoted_identifier_len(&definition[at..])?;
        let inner = definition[at + 1..at + close - 1].replace("\"\"", "\"");
        let (escape, end) = unicode_escape_clause(definition, at + close)?;
        let decoded = pbps_model::module::decode_unicode_escapes(&inner, escape)?;
        out.truncate(n - 2);
        let spelled = format!("\"{}\"", decoded.replace('"', "\"\""));
        let span = end - at + 2;
        out.push_str(&spelled);
        let breaks = definition[at..end].matches('\n').count();
        for _ in spelled.len() + breaks..span {
            out.push(' ');
        }
        for _ in 0..breaks {
            out.push('\n');
        }
        Some(end)
    }

    /// Decode the SQL string before scanning the source it contains. Padding
    /// retains subsequent clause offsets without splitting names in the body.
    fn quoted_body(
        &self,
        definition: &str,
        at: usize,
        prefix_len: usize,
        out: &mut String,
    ) -> Option<usize> {
        let literal = sql_string(definition, at - prefix_len)?;
        blank(out, '\'');
        out.push_str(&self.code_only(&literal.contents));
        for _ in out.len() + literal.breaks.len()..literal.end {
            out.push(' ');
        }
        out.push_str(&literal.breaks);
        Some(literal.end)
    }

    /// Reads the dollar-quoted string that opens at `at` with a tag of `len`
    /// bytes, and returns the offset the code after it resumes at.
    ///
    /// A routine's body is a dollar-quoted string on this engine, and the
    /// name scans exist to read what the body says — blanked, every routine
    /// would call nothing and depend on nothing. A dollar-quoted *datum* in a
    /// view is a literal like any other, and a name inside one drew an edge
    /// to a view that the datum never depends on; with the other direction
    /// real, that edge closed a cycle and the dependent was created first
    /// (DECISIONS 315). The two are told apart by what precedes the string:
    /// a body follows the word `AS`, and a datum never does — measured, `AS
    /// $x$` where a view's alias would go is a syntax error, so a
    /// dollar-quoted string after `AS` is a body unless LANGUAGE identifies
    /// a native library/symbol (checked before this scan). The body is lexed
    /// as code by the same rules: its own
    /// literals and comments are blanked, an `E'…'` by the escape rule, and a
    /// dollar-quoted datum inside it by this one. Its tags are blanked too:
    /// a delimiter is not a name, and one that read as code matched a module
    /// named `$a$`.
    fn dollar_quoted_string(
        &self,
        definition: &str,
        at: usize,
        len: usize,
        body: bool,
        out: &mut String,
    ) -> usize {
        let tag = &definition[at..at + len];
        let inner_start = at + len;
        let (inner_end, end) = match definition[inner_start..].find(tag) {
            Some(j) => (inner_start + j, inner_start + j + len),
            // Nothing closes it. The engine would refuse the definition; the
            // scan reads it the way the engine's lexer would have, to its end.
            None => (definition.len(), definition.len()),
        };
        if body {
            // The tags are delimiters, not code: `$a$` is never a name, and
            // kept, it matched a module named `$a$` and drew an edge from
            // every routine delimited by it.
            for ch in tag.chars() {
                blank(out, ch);
            }
            out.push_str(&self.code_only(&definition[inner_start..inner_end]));
            for ch in definition[inner_end..end].chars() {
                blank(out, ch);
            }
        } else {
            for ch in definition[at..end].chars() {
                blank(out, ch);
            }
        }
        end
    }
}

struct SqlString {
    contents: String,
    end: usize,
    breaks: String,
}

// One quoted piece, without PostgreSQL's continuation or escape decoding.
// The strict predicate cursor shares termination/doubling with the existing
// string reader, but must not inherit PostgreSQL's newline continuation.
fn quoted_piece(text: &str, mut at: usize, close: char, escape: bool) -> Option<(String, usize)> {
    let mut piece = String::new();
    loop {
        let ch = text.get(at..)?.chars().next()?;
        at += ch.len_utf8();
        if ch == close {
            if text[at..].starts_with(close) {
                piece.push(close);
                at += close.len_utf8();
            } else {
                return Some((piece, at));
            }
        } else {
            piece.push(ch);
            if escape && ch == '\\' {
                let escaped = text[at..].chars().next()?;
                piece.push(escaped);
                at += escaped.len_utf8();
            }
        }
    }
}

/// PostgreSQL's Sconst forms, shared by routine bodies and language names.
/// B/X/N prefixes are not accepted in those grammar positions.
fn sql_string(definition: &str, at: usize) -> Option<SqlString> {
    let text = &definition[at..];
    if text.starts_with('$')
        && let Some(len) = dollar_tag(text)
    {
        let tag = &text[..len];
        let close = len + text[len..].find(tag)?;
        return Some(SqlString {
            contents: text[len..close].to_owned(),
            end: at + close + len,
            breaks: String::new(),
        });
    }
    let escape = text.starts_with("E'") || text.starts_with("e'");
    let unicode = text.starts_with("U&'") || text.starts_with("u&'");
    let prefix = if escape {
        1
    } else if unicode {
        2
    } else {
        0
    };
    if !text[prefix..].starts_with('\'') {
        return None;
    }
    let mut contents = Vec::new();
    let mut high_surrogate = None;
    let mut breaks = String::new();
    let mut cursor = at + prefix + 1;
    loop {
        let (piece, end) = quoted_piece(definition, cursor, '\'', escape)?;
        cursor = end;
        if escape {
            // E escapes are read within each piece: E'\x' ⏎ '63' is x63,
            // not c. The prefix still applies to every continued piece.
            escape_piece(&piece, &mut contents, &mut high_surrogate)?;
        } else {
            contents.extend_from_slice(piece.as_bytes());
        }
        let (after, continues) = after_string_gap(&definition[cursor..]);
        if !continues || !after.starts_with('\'') {
            break;
        }
        let next = definition.len() - after.len();
        breaks.extend(
            definition[cursor..next]
                .chars()
                .filter(|c| matches!(c, '\r' | '\n')),
        );
        cursor = next + 1;
    }
    if high_surrogate.is_some() {
        return None;
    }
    let mut contents = String::from_utf8(contents).ok()?;
    if unicode {
        let (escape, end) = unicode_escape_clause(definition, cursor)?;
        breaks.extend(
            definition[cursor..end]
                .chars()
                .filter(|c| matches!(c, '\r' | '\n')),
        );
        cursor = end;
        contents = pbps_model::module::decode_unicode_escapes(&contents, escape)?;
    }
    if contents.contains('\0') {
        return None;
    }
    Some(SqlString {
        contents,
        end: cursor,
        breaks,
    })
}

/// Byte escapes may form one UTF-8 character across continued pieces; decode
/// to bytes first and validate UTF-8 only after the complete constant is read.
fn escape_piece(piece: &str, out: &mut Vec<u8>, high: &mut Option<u32>) -> Option<()> {
    let bytes = piece.as_bytes();
    let mut cursor = 0;
    while cursor < bytes.len() {
        let byte = bytes[cursor];
        cursor += 1;
        if byte != b'\\' {
            if high.is_some() {
                return None;
            }
            out.push(byte);
            continue;
        }
        let escaped = *bytes.get(cursor)?;
        cursor += 1;
        if matches!(escaped, b'u' | b'U') {
            let digits = if escaped == b'u' { 4 } else { 8 };
            let mut code = 0u32;
            for _ in 0..digits {
                code = code
                    .checked_mul(16)?
                    .checked_add((*bytes.get(cursor)? as char).to_digit(16)?)?;
                cursor += 1;
            }
            let code = match (high.take(), code) {
                (None, 0xD800..=0xDBFF) => {
                    *high = Some(code);
                    continue;
                }
                (Some(h), 0xDC00..=0xDFFF) => 0x10000 + ((h - 0xD800) << 10) + (code - 0xDC00),
                (None, code) => code,
                (Some(_), _) => return None,
            };
            let mut encoded = [0; 4];
            out.extend_from_slice(char::from_u32(code)?.encode_utf8(&mut encoded).as_bytes());
            continue;
        }
        if high.is_some() {
            return None;
        }
        let value = if escaped == b'x' || matches!(escaped, b'0'..=b'7') {
            let (radix, limit, mut value, mut digits) = if escaped == b'x' {
                (16, 2, 0u32, 0)
            } else {
                (8, 3, u32::from(escaped - b'0'), 1)
            };
            while digits < limit {
                let Some(digit) = bytes.get(cursor).and_then(|b| (*b as char).to_digit(radix))
                else {
                    break;
                };
                value = value * radix + digit;
                cursor += 1;
                digits += 1;
            }
            if digits == 0 { escaped } else { value as u8 }
        } else {
            match escaped {
                b'b' => 8,
                b'f' => 12,
                b'n' => b'\n',
                b'r' => b'\r',
                b't' => b'\t',
                other => other,
            }
        };
        out.push(value);
    }
    Some(())
}

/// Past PostgreSQL's whitespace and comments following one piece of a string
/// constant, and whether what they separate can still be a *continuation* of
/// it.
///
/// **Measured**, and neither half is the obvious one:
///
/// ```text
/// '01/02/' -- c ⏎ '2026'     -> 01/02/2026     a line comment is part of the
/// '01/02/' -- /* x ⏎ '2026'  -> 01/02/2026     gap, and the newline that ends
///                                              it is the newline a
///                                              continuation needs
/// '01/02/' /* c */ ⏎ '2026'  -> syntax error   a block comment ends the
/// '01/02/' ⏎ /* c */ '2026'  -> syntax error   possibility of a continuation,
/// '01/02/' /* -- x ⏎ */ '2026' -> syntax error wherever the newline stands
/// '01/02/2026' -- c          -> 01/02/2026     after the last piece either
/// '01/02/2026' /* c */       -> 01/02/2026     comment is only trailing text
/// ```
///
/// So the two comment forms are not interchangeable here, which is why they
/// are scanned rather than skipped together: the engine's `{whitespace}` rule
/// counts a `--` comment among the things a continuation may be written
/// across, and does not count a `/* … */` one (DECISIONS 278).
pub fn after_string_gap(mut text: &str) -> (&str, bool) {
    let mut newline = false;
    let mut blocked = false;
    loop {
        let trimmed = text.trim_start_matches(|c: char| c.is_ascii_whitespace());
        newline |= text[..text.len() - trimmed.len()].contains(['\r', '\n']);
        text = trimmed;
        if let Some(comment) = text.strip_prefix("--") {
            let Some(end) = comment.find(['\r', '\n']) else {
                return ("", newline);
            };
            newline = true;
            text = &comment[end + 1..];
        } else if let Some(comment) = text.strip_prefix("/*") {
            let mut depth = 1usize;
            let mut cursor = 0;
            while cursor < comment.len() && depth > 0 {
                if comment[cursor..].starts_with("/*") {
                    depth += 1;
                    cursor += 2;
                } else if comment[cursor..].starts_with("*/") {
                    depth -= 1;
                    cursor += 2;
                } else {
                    cursor += comment[cursor..].chars().next().unwrap().len_utf8();
                }
            }
            if depth != 0 {
                return (text, false);
            }
            blocked = true;
            text = &comment[cursor..];
        } else {
            return (text, newline && !blocked);
        }
    }
}

/// The length of the `"…"` at the front of `text`, a doubled quote being a
/// quote inside the name; `None` where it never closes. `text` must start with
/// the opening quote.
///
/// Public because `pbps-pg` steps over a deparsed name with it, and a second
/// spelling of the doubled-quote rule is how two readers come to disagree.
#[must_use]
pub fn quoted_identifier_len(text: &str) -> Option<usize> {
    let mut at = 1;
    loop {
        let close = at + text[at..].find('"')?;
        at = close + 1;
        if text[at..].starts_with('"') {
            at += 1;
        } else {
            return Some(at);
        }
    }
}

/// Where the block comment opening at `at` closes (the offset just past its
/// final `*/`), or `None` where it never does.
///
/// Byte-wise, and safely so: `/` and `*` are ASCII, and a UTF-8 continuation
/// byte is never an ASCII byte, so no multi-byte character can contain a false
/// opener or closer, and every offset returned is a character boundary.
/// Stepping two bytes past each delimiter is what keeps `/*/` from reading as
/// an opener that also closes itself. They **nest** on both measured engines,
/// which is why this counts depth rather than looking for the first `*/`
/// (see [`Lexicon`]'s own note): ending early would read the rest of the outer
/// comment as code.
///
/// `at` is where an opener starts. A `*/` met at depth zero is no closer, so a
/// start that is not an opener skips it rather than subtracting from zero: an
/// unmatched `*/` makes this read no comment there, where a wrapping
/// subtraction would make it read to the end of the text.
///
/// Public because `pbps-mssql` skips the comments in a stored module header
/// with it, and a second spelling of the nesting rule is how two readers come
/// to disagree about where a comment ends.
#[must_use]
pub fn closing_block_comment(text: &str, at: usize) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut depth = 0usize;
    let mut i = at;
    while i + 1 < bytes.len() {
        match (bytes[i], bytes[i + 1]) {
            (b'/', b'*') => {
                depth += 1;
                i += 2;
            }
            (b'*', b'/') if depth > 0 => {
                depth -= 1;
                i += 2;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => i += 1,
        }
    }
    None
}

/// Blanks `ch` in `out`, keeping a line break so that line structure and
/// positions survive.
/// Which literal opens at the start of `text`, by its prefix: `'` for a
/// plain one, `e` for `E'`, `u` for `U&'`, and `n`, `b` or `x` for theirs.
fn literal_start(text: &str) -> Option<char> {
    let lower = text.get(..3).unwrap_or(text).to_ascii_lowercase();
    if lower.starts_with('\'') {
        Some('\'')
    } else if lower.starts_with("u&'") {
        Some('u')
    } else {
        let mut chars = lower.chars();
        match (chars.next(), chars.next()) {
            (Some(p @ ('e' | 'n' | 'b' | 'x')), Some('\'')) => Some(p),
            _ => None,
        }
    }
}

fn blank(out: &mut String, ch: char) {
    if matches!(ch, '\n' | '\r') {
        out.push(ch);
    } else {
        for _ in 0..ch.len_utf8() {
            out.push(' ');
        }
    }
}

/// Whether the code lexed so far ends with the keyword `AS` as a word of its
/// own — `has` does not end with it, and neither does `x$as`, nor
/// `as\u{a0}`: the gap before the string is whitespace the dialect does
/// not count as a name byte, and a Unicode trim took the non-breaking space
/// off a type named `as\u{a0}` and read a datum it was applied to as a body.
/// Measured, `SELECT as\u{a0} $$app.a$$` is that type applied to a string,
/// and a valid view.
///
/// It is asked of the *lexed* text, so a comment between the keyword and the
/// string it introduces is already a run of blanks: measured, `AS /* c */ $$
/// SELECT 1 $$` is accepted as a body.
fn follows_the_word_as(code: &str, continues: fn(char) -> bool) -> bool {
    let code = code.trim_end_matches(|c: char| c.is_whitespace() && !continues(c));
    let Some(start) = code.len().checked_sub(2) else {
        return false;
    };
    code.is_char_boundary(start)
        && code[start..].eq_ignore_ascii_case("as")
        && !code[..start].chars().next_back().is_some_and(continues)
}

impl Lexicon {
    /// Blanks a string prefix that `out` ends with, where it is one: a
    /// prefix is part of the literal's token, and a name before a literal is
    /// something else — measured, `note'x'` is the type `note` applied to a
    /// string, and `áE'a\'` that name applied to `a\` (see
    /// [`continues_ident`]).
    fn blank_string_prefix(&self, out: &mut String) -> Option<&'static str> {
        for prefix in self.string_prefixes {
            let n = prefix.len();
            if out.len() < n || !out.is_char_boundary(out.len() - n) {
                continue;
            }
            let start = out.len() - n;
            if out[start..].eq_ignore_ascii_case(prefix)
                && !out[..start]
                    .chars()
                    .next_back()
                    .is_some_and(self.identifier_continues)
            {
                out.truncate(start);
                for _ in 0..n {
                    out.push(' ');
                }
                return Some(prefix);
            }
        }
        None
    }
}

/// The length in bytes of the `UESCAPE 'x'` clause at the front of `text`,
/// leading whitespace included, or `None` where there is not one.
///
/// The clause is part of the token it follows — a `U&'…'` literal or a
/// `U&"…"` name — and the escape may be almost any punctuation: measured, the
/// engine takes `,`, `(`, `)`, `[`, `]` and `.`, and refuses a quote, a `+`, a
/// hex digit and whitespace (DECISIONS 301). What the escape *is* does not
/// matter to a literal whose contents are blanked either way; that the clause
/// is not code does.
fn uescape_clause_len(text: &str) -> Option<usize> {
    let (_, end) = unicode_escape_clause(text, 0)?;
    (end > 0).then_some(end)
}

/// Both Unicode identifiers and strings carry this clause. Its character is
/// itself an SQL string, so E'!' and dollar quoting must use the same decoder.
fn unicode_escape_clause(definition: &str, at: usize) -> Option<(char, usize)> {
    let after = after_string_gap(&definition[at..]).0;
    if !after
        .get(..7)
        .is_some_and(|word| word.eq_ignore_ascii_case("uescape"))
        || after[7..].chars().next().is_some_and(continues_ident)
    {
        return Some(('\\', at));
    }
    let operand = after_string_gap(&after[7..]).0;
    let clause = sql_string(definition, definition.len() - operand.len())?;
    let mut chars = clause.contents.chars();
    let escape = chars.next()?;
    if chars.next().is_some()
        || escape.is_ascii_hexdigit()
        || escape.is_whitespace()
        || matches!(escape, '+' | '\'' | '"')
    {
        return None;
    }
    Some((escape, clause.end))
}

/// The length in bytes of the `$tag$` that `s` opens with, if it opens with one.
///
/// The tag follows the rules of an unquoted identifier and may not contain a
/// `$`, so `$1.00` and a SQL Server identifier like `total$` are not tags —
/// which is why this is a question and not an assumption.
fn dollar_tag(s: &str) -> Option<usize> {
    for (j, c) in s[1..].char_indices() {
        if c == '$' {
            return Some(j + 2);
        }
        // The tag follows the identifier grammar, minus the `$` that ends it
        // and minus a digit in first place: `dolq_start [A-Za-z\200-\377_]`,
        // `dolq_cont` the same plus the digits.
        if !continues_ident(c) || (j == 0 && c.is_ascii_digit()) {
            return None;
        }
    }
    None
}

/// A fold for comparing identifiers that can only make more of them equal:
/// lowercase, with the dot `İ` lowercases into dropped and the dotless `ı`
/// taken as `i`. A Turkish collation binds `[i]` to a column named `İ`, and
/// plain lowercasing turns `İ` into `i` plus a combining dot that no `i` in
/// the code matches (#1174 review).
fn identifier_fold(text: &str) -> String {
    text.chars()
        .flat_map(char::to_lowercase)
        .filter(|c| *c != '\u{307}')
        .map(|c| if c == 'ı' { 'i' } else { c })
        .collect()
}

/// Whether `c` is a character PostgreSQL counts as part of an unquoted
/// identifier once one has started.
///
/// The engine's grammar is over **bytes**, not Unicode classes (DECISIONS 233):
/// `ident_cont [A-Za-z\200-\377_0-9\$]`. Every byte of a non-ASCII character is
/// ≥ 0x80, so "not ASCII" is the whole of that half. `char::is_alphanumeric` is
/// a different set and a smaller one, and the difference is not exotic: `á`
/// spelled `a` then U+0301 continues an identifier for the engine and ends one
/// for Rust. Measured on 18.6 — `á$tag$` is one name, and `áE'a\'` is that name
/// applied to the two-character string `a\`, not an escape string.
///
/// The rule is PostgreSQL's, and every caller is behind a PostgreSQL-only flag:
/// SQL Server has neither dollar quoting nor escape strings, so its scan never
/// asks the question.
///
/// Public because `pbps-pg` asks it too — its emitter has to know where a
/// dollar-quoted literal ends before it can say whether a default is one — and
/// a second spelling of this rule is how the difference above gets rediscovered
/// (PITFALLS, "one rule, spelled in three places").
pub fn continues_ident(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '$' || !c.is_ascii()
}

/// Whether the character at `at` continues an identifier instead of starting a
/// token of its own.
///
/// `$` is a legal identifier character in both engines, so `a$b$c` is one name
/// and not a name followed by a dollar-quoted string. Without this the `$b$` in
/// the middle would open a literal that the rest of the definition never
/// closes.
fn continues_identifier(text: &str, at: usize) -> bool {
    text[..at].chars().next_back().is_some_and(continues_ident)
}

/// Whether the quote at `at` is the one in an `E'…'`.
///
/// The `E` has to be a token of its own: `note'x'` is an identifier followed by
/// a plain string, and reading its final `e` as the escape prefix would arm the
/// backslash rule over a literal that has no such rule.
fn opens_escape_string(text: &str, at: usize) -> bool {
    let before = &text[..at];
    let mut chars = before.chars().rev();
    match chars.next() {
        Some('e' | 'E') => !chars.next().is_some_and(continues_ident),
        Some(_) | None => false,
    }
}

/// A module a plan keeps that would still name something the plan removes
/// ([`Dialect::stale_names`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StaleName {
    /// The module the declarations keep.
    pub module: ModuleId,
    /// The name its text holds, as the removed object spelt it.
    pub name: String,
    /// What the plan does, as a refusal says it ("drops the column").
    pub removal: &'static str,
    /// The removed object's full name, escaped as a message shows it.
    pub object: String,
}

/// Managed dependents an engine requires rebuilt around a column type change.
/// The differ turns these facts into ordinary changes before ordering and risk
/// classification. Expressions are opaque, so CHECKs and filtered indexes are
/// conservatively selected at table scope; named column lists are exact.
#[derive(Debug, Clone, Copy, Default)]
pub struct RetypeDependents {
    pub keys_and_indexes: bool,
    pub checks: bool,
    pub filtered_indexes: bool,
    pub foreign_keys: bool,
}

impl RetypeDependents {
    /// Either's dependents.
    #[must_use]
    pub fn and(self, other: RetypeDependents) -> RetypeDependents {
        RetypeDependents {
            keys_and_indexes: self.keys_and_indexes || other.keys_and_indexes,
            checks: self.checks || other.checks,
            filtered_indexes: self.filtered_indexes || other.filtered_indexes,
            foreign_keys: self.foreign_keys || other.foreign_keys,
        }
    }

    /// What one `ALTER COLUMN` that retypes a column has to have out of its
    /// way: the type change's own dependents, with a collation change's and a
    /// nullability change's in the same statement (#1175, #1363). The differ
    /// rebuilds these around the step (`recreate_retyped_dependents`), and the
    /// step's engine effects require them gone (#1998), from this one answer.
    pub fn of_retype(
        dialect: &(impl Dialect + ?Sized),
        (from, to): (&ColumnType, &ColumnType),
        recollates: bool,
        nullability: Option<bool>,
    ) -> RetypeDependents {
        let mut dependents = dialect.retype_dependents(from, to);
        if recollates {
            dependents = dependents.and(dialect.recollate_dependents());
        }
        if let Some(to_nullable) = nullability {
            dependents = dependents.and(dialect.nullability_dependents(to_nullable));
        }
        dependents
    }
}

/// What [`Dialect::range_series`] is asked (#1789).
///
/// Text, not parsed values: how a bound is spelled and what a step of
/// `--every` is belong to the engine, and the CLI holds neither.
#[derive(Debug, Clone, Copy)]
pub struct RangeSeriesRequest<'a> {
    /// The declarations: the parent, every partition declared under it, and
    /// every table a generated name must not meet.
    pub schema: &'a Schema,
    pub parent: &'a TableName,
    /// The step, as the user wrote it: `1month`, `7day`, or a plain count for
    /// an integer key.
    pub every: &'a str,
    /// The exclusive end of the last partition, spelled as the key's value.
    pub until: &'a str,
    /// Where the first partition starts. Accepted only when the parent
    /// declares no range yet; otherwise the series starts where the last one
    /// ends.
    pub from: Option<&'a str>,
}

/// One range partition to add: its name and its bound, one value per end,
/// each spelled as the engine prints it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeriesPartition {
    pub name: TableName,
    pub from: String,
    pub to: String,
}

/// What [`Dialect::range_series`] answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RangeSeries {
    /// Where the series starts: the end of the highest declared range, or
    /// `from`.
    pub start: String,
    /// The partitions to add, in order. Empty when the declarations already
    /// reach `until`: that is an answer, not a failure.
    pub partitions: Vec<SeriesPartition>,
}

/// Pure evidence validation failures shared with saved-artifact admission.
#[derive(Debug, thiserror::Error)]
pub enum PlanAnalysisError {
    #[error(transparent)]
    Evidence(#[from] pbps_model::resolver::EvidenceError),
    #[error("this build cannot enforce resolver evidence for {}", pbps_model::escape::Escaped(.0))]
    Unsupported(String),
}

/// A read-only logical payload, without emission authority.
pub trait PlanPayload {
    fn changes(&self) -> &pbps_model::ChangeSet;
    fn mode(&self) -> pbps_model::PlanMode;
    /// One whole operation per genuinely unsplit logical input. Source-mapped
    /// routes override this with their retained identities; a final position
    /// must not replace the source of an expanded or reordered operation.
    fn operations(&self) -> pbps_model::operation::Operations {
        pbps_model::operation::Operations::of_plan(&self.changes().changes)
    }
}

/// Certified emission, separate from dynamically dispatched semantic queries.
/// Each real engine fixes `Plan` to diff's sealed view branded by that engine,
/// so erasing a semantic dialect cannot erase execution authority (DEC-1959.5).
pub trait PlanDialect: Dialect {
    type Plan: ?Sized;

    /// Bootstrap's fixed prerequisite guard, derived from declarations and
    /// trust settings rather than caller-supplied SQL (DEC-2181.1).
    fn bootstrap_guard(
        &self,
        _schema: &Schema,
        _trusted: &BTreeSet<pbps_model::RoleName>,
    ) -> Result<Option<Statement>, DialectError> {
        Ok(None)
    }

    /// Prepare plan-local context once, while retaining the certified input
    /// and the selected emission mode. Single-position callers may use emit;
    /// loops must keep this function instead of preparing it per change.
    fn prepare_emission<'a>(
        &'a self,
        plan: &'a Self::Plan,
        mode: pbps_model::PlanMode,
    ) -> lower::Emission<'a> {
        Box::new(move |position| match mode {
            pbps_model::PlanMode::Transactional => self.emit(plan, position),
            pbps_model::PlanMode::Staged => self.emit_staged(plan, position),
        })
    }

    /// Emits one position of the engine's certified input. The associated type
    /// avoids a dialect -> diff dependency; concrete engines cannot substitute
    /// an unsealed user-defined view (DEC-1959.5).
    fn emit(&self, _plan: &Self::Plan, _position: usize) -> Result<Vec<Statement>, DialectError> {
        Err(DialectError::Unsupported {
            dialect: self.name(),
            feature: "ordered SQL generation".to_owned(),
        })
    }

    fn emit_staged(
        &self,
        plan: &Self::Plan,
        position: usize,
    ) -> Result<Vec<Statement>, DialectError> {
        self.emit(plan, position)
    }
}

/// What one text can name, as [`Dialect::generation_names_of`] reads it: a
/// superset of what the exact questions answer yes to, never a guess.
pub trait TextNames {
    /// Whether [`Dialect::generation_may_call`] can say yes for `name`.
    fn may_call(&self, name: &str) -> bool;
    /// Whether [`Dialect::generation_names_table`] can say yes for `table`.
    fn may_name_table(&self, table: &pbps_model::TableName) -> bool;
}

/// The answer of a dialect that has not read the text: every name may be there.
pub struct AnyNames;

impl TextNames for AnyNames {
    fn may_call(&self, _name: &str) -> bool {
        true
    }
    fn may_name_table(&self, _table: &pbps_model::TableName) -> bool {
        true
    }
}

/// Dialect knowledge that needs no database connection.
///
/// A question whose answer would say "none" or give a constant has no default:
/// every dialect, test dialects included, writes its own answer, so adding a
/// question stops the build until each one has (DEC-3444.2). A dialect that
/// writes only the questions that were required before does not compile:
///
/// ```compile_fail,E0046
/// struct Engine;
/// impl pbps_dialect::Dialect for Engine {
///     pbps_dialect::answers_of!(
///         pbps_dialect::MinimalDialect =>
///         name, normalize_type, type_change_risk, fold_ident, quote_ident, lexicon,
///         validate_table, intermediate_tables, transaction_framing, probe_framing
///     );
/// }
/// ```
///
/// The defaults left are shared logic, forwards to another question, refusals
/// that name the missing feature, and answers that are a plain function of
/// their argument.
pub trait Dialect {
    /// Pure engine-specific evidence validation at saved-artifact admission.
    fn validate_plan_analysis(
        &self,
        plan: &pbps_model::SavedPlan,
    ) -> Result<(), PlanAnalysisError> {
        plan.validate_analysis()?;
        if matches!(
            &plan.analysis,
            pbps_model::resolver::PlanAnalysis::Resolved(_)
        ) {
            return Err(PlanAnalysisError::Unsupported(plan.dialect.clone()));
        }
        Ok(())
    }

    /// Expands only declarations into the permissions compared and planned.
    /// Reads and recorded snapshots must retain the access actually observed.
    fn implied_grants(&self, schema: &mut Schema);

    fn name(&self) -> &'static str;

    /// Dependencies that cannot remain standing while this type changes.
    /// Engines that perform their own dependency maintenance need no extra
    /// changes. Defaults remain part of the column and are the emitter's work.
    fn retype_dependents(&self, from: &ColumnType, to: &ColumnType) -> RetypeDependents;

    /// Dependencies that cannot remain standing while a column moves to the
    /// replacement of an enum rebuilt under its uid (DEC-1635.7). None on
    /// an engine without declared enums, which only PostgreSQL has.
    fn enum_rebuild_dependents(&self) -> RetypeDependents;

    /// Dependencies that cannot remain standing while a column's collation
    /// changes (#1175). None on an engine without column
    /// collations in the model, which refuses the change before it gets here.
    fn recollate_dependents(&self) -> RetypeDependents;

    /// Dependencies that cannot remain standing while a column's
    /// nullability changes to `to_nullable` (#1363), alone or in the same
    /// statement as a type change. None on an engine that changes
    /// nullability in place, which needs no extra changes.
    fn nullability_dependents(&self, to_nullable: bool) -> RetypeDependents;

    /// Whether the engine can join a referencing column of one type to a
    /// referenced column of another in a foreign key (#2359). `Some(false)`
    /// only where it is known to refuse the key, so a caller refuses a plan on
    /// it; `None` where this dialect cannot say, which refuses nothing. Both
    /// types are normalized, and the answer is directional: an integer column
    /// may reference a numeric key and not the other way round.
    fn foreign_key_types_compatible(
        &self,
        referencing: &ColumnType,
        referenced: &ColumnType,
    ) -> Option<bool>;

    /// Expands aliases and fills in omitted default arguments, so that two
    /// semantically identical spellings become the same value.
    ///
    /// This step is a precondition for diff being correct: unless `INTEGER` and
    /// `int` converge on one value first, every run reports a type change.
    ///
    /// # The contract (ADR-0011 Amendment 3)
    ///
    /// Normalization is **idempotent**, and its output is **what introspection
    /// reads back for a column declared that way**. A spelling for which that is
    /// impossible is an error, not something to normalize.
    ///
    /// The second half is the one that had to be written down. PostgreSQL's
    /// `serial` is the proof: it is a macro, not a type — the column is created
    /// as `integer` with an owned sequence, and `integer` is what comes back.
    /// Normalized to anything at all it produces a schema that differs from
    /// itself on every single run, which is the permanent phantom change. The
    /// contract makes that a refusal instead, and the refusal names what to
    /// declare in its place (DECISIONS 227).
    fn normalize_type(&self, ty: &ColumnType) -> Result<ColumnType, DialectError>;

    /// Judges how safe a type change is. The caller is responsible for calling
    /// [`normalize_type`](Dialect::normalize_type) first — **and the
    /// implementation must not depend on it having happened.**
    ///
    /// The second half is not belt and braces. One caller cannot honour the
    /// first: `validate_saved_plan` re-derives a plan file's risks *because the
    /// file may have been edited*, so the types it passes are spelled however
    /// the editor liked. Unnormalized, an alias reads as a change between two
    /// unrelated types and blocks a plan that changes nothing, and an omitted
    /// argument reads as the wrong type and can let a narrowing past the gate.
    /// Both dialects therefore normalize again here, which costs nothing.
    ///
    /// A type that does not normalize ends the question: the answer is
    /// [`TypeChangeRisk::Incompatible`], not the classification of the declared
    /// value. Carrying it on looks conservative and is not — a rejected
    /// *modifier* keeps a base every family claims, so the family reads the
    /// modifier as one the engine would accept and can call it `Safe`.
    fn type_change_risk(&self, from: &ColumnType, to: &ColumnType) -> TypeChangeRisk;

    /// Whether this engine holds an object's `description` as its comment: the
    /// differ compares and plans descriptions only where it does (#2729). An engine
    /// that does not behaves as before: a description there is free text no
    /// catalog is asked for. SQL Server follows in its own issue.
    fn holds_descriptions(&self) -> bool;

    /// Whether this engine takes a recorded conversion (`pbps convert`, #2331).
    /// Only an engine whose `ALTER COLUMN ... TYPE` has a `USING` clause: the
    /// other converts implicitly, so a record there would promise an
    /// expression nothing runs (ADR-0012 section 5).
    fn records_conversions(&self) -> bool;

    /// Whether the engine refuses this retype unless a conversion is recorded
    /// for it: no automatic cast, or one that reads a session setting where
    /// the declarations say nothing. Normalized types, as for
    /// [`Dialect::type_change_risk`]; `false` for an engine that records none.
    fn type_change_needs_using(&self, from: &ColumnType, to: &ColumnType) -> bool;

    /// Judge stored values independently of the SQL that moves them. `value`
    /// is the engine-quoted stored expression used to build probe material.
    fn value_change(&self, values: &pbps_model::ValueChange, _value: &str) -> ValueChangeVerdict {
        let (risk, needs_using) = match values {
            pbps_model::ValueChange::Cast {
                from,
                to,
                arrays,
                using,
            } => {
                let shape = |ty: &ColumnType| {
                    if *arrays > 0 {
                        ty.clone().into_array()
                    } else {
                        ty.clone()
                    }
                };
                let (from, to) = (shape(from), shape(to));
                (
                    self.type_change_risk(&from, &to),
                    (using.is_none() && self.type_change_needs_using(&from, &to))
                        .then_some(ConversionRequired::Incompatible),
                )
            }
            pbps_model::ValueChange::Relabel { .. } => (TypeChangeRisk::Safe, None),
        };
        ValueChangeVerdict {
            needs_using,
            risk,
            probe: ValueProbe::None,
        }
    }

    /// Derives the complete risk set for planning and saved-plan verification.
    /// Defaults use this engine's identifier boundary; persisted risks are
    /// checked against this same answer so artifact validation cannot disagree.
    fn change_risks(&self, change: &Change) -> std::collections::BTreeSet<RiskClass> {
        let mut risks = change.intrinsic_risks_with(self.lexicon().identifier_continues);
        if let Change::Partition(PartitionChange::CopyTableRows(copy)) = change {
            for column in &copy.columns {
                if let Some(source) = &column.source {
                    let mut previous = (&source.ty, &source.collation);
                    for (ty, collation) in
                        column.stages.iter().map(|s| (&s.cast, &s.collation)).chain(
                            column
                                .stages
                                .is_empty()
                                .then_some((&column.cast, &column.collation)),
                        )
                    {
                        if let Some(risk) = self.type_change_risk(previous.0, ty).risk_class() {
                            risks.insert(risk);
                        }
                        if previous.1 != collation
                            && let Some(risk) = self.collation_change_risk(ty)
                        {
                            risks.insert(risk);
                        }
                        previous = (ty, collation);
                    }
                }
            }
        }
        if let Some(values) = change.value_change() {
            if let Some(risk) = self.value_change(&values, "").risk.risk_class() {
                risks.insert(risk);
            }
        } else if let Change::Column(ColumnChange::AlterColumnType { from, to, .. }) = change
            && let Some(risk) = self.type_change_risk(from, to).risk_class()
        {
            // Scalar/array crossings have no shared leaf shape.
            risks.insert(risk);
        }
        if let Change::Column(ColumnChange::AlterColumnType {
            to,
            from_collation,
            to_collation,
            ..
        }) = change
            && from_collation != to_collation
            && let Some(risk) = self.collation_change_risk(to)
        {
            risks.insert(risk);
        }
        risks
    }

    /// The risk of moving a column of type `to` to another collation
    /// (#1175), beyond what its type change carries: `None` when it adds none.
    fn collation_change_risk(&self, to: &ColumnType) -> Option<RiskClass>;

    /// The canonical form of an unquoted identifier in this dialect.
    ///
    /// PostgreSQL folds to lowercase; SQL Server keeps it as written. Name
    /// comparison must go through this, or names read back by introspection will
    /// not line up with the declarations and drift detection will cry wolf daily.
    fn fold_ident<'a>(&self, ident: &'a str) -> Cow<'a, str>;

    /// Quotes an identifier for embedding in SQL.
    fn quote_ident(&self, ident: &str) -> Result<String, DialectError>;

    /// This engine's lexis, for the definition scanner (ADR-0011 Amendment 2).
    ///
    /// Required, and deliberately so. [`normalize_definition`] used to carry a
    /// default that was really one engine's scanner wearing a neutral name: it
    /// opened a quoted region on `[`, which is SQL Server's identifier quote
    /// and PostgreSQL's array subscript, and it knew neither `E'…'` nor
    /// `$tag$…$tag$`. Two of the three failures that caused were **silent** —
    /// two definitions returning different strings compared equal, so the
    /// change was never planned at all. A dialect can no longer get
    /// normalization without saying what its literals are.
    ///
    /// [`normalize_definition`]: Dialect::normalize_definition
    fn lexicon(&self) -> Lexicon;

    /// The parts of a new table whose generation needs a planned function.
    /// Pure engine policy: callers supply recorded column identities and
    /// whether a called reader needs the complete shape. Connection
    /// capabilities are immutable inputs to the dialect.
    fn generated_table_parts(
        &self,
        change: &Change,
        ids: &pbps_model::IdsFile,
        functions: &[pbps_model::ModuleId],
        needs_complete_shape: bool,
    ) -> Result<Option<Vec<Change>>, DialectError>;

    /// A precise annotation first asks for an existing legal creation recipe.
    /// This reuses the engine's maximal typed decomposition, without scratch
    /// setup, fills, trials or a new execution group. None leaves the group
    /// indivisible; demanded new engine facets are a separate capability.
    fn annotation_parts(
        &self,
        change: &Change,
        ids: &pbps_model::IdsFile,
        functions: &[pbps_model::ModuleId],
        needs_complete_shape: bool,
        _demanded: creation::Request<'_>,
        _required_columns: &std::collections::BTreeSet<pbps_model::ColumnName>,
    ) -> Result<Option<Vec<Change>>, DialectError> {
        self.creation_parts(
            change,
            ids,
            functions,
            needs_complete_shape,
            _demanded,
            _required_columns,
        )
    }

    /// Surfaces required in a table's CREATE by this engine's options/kind.
    /// This is transient recipe metadata, never persisted annotation intent.
    fn creation_inline(
        &self,
        name: &pbps_model::TableName,
        table: &pbps_model::Table,
    ) -> creation::Inline;

    /// Engine-owned demand recipe, beneath the shared annotation identity seam.
    fn creation_parts(
        &self,
        change: &Change,
        ids: &pbps_model::IdsFile,
        functions: &[pbps_model::ModuleId],
        needs_complete_shape: bool,
        _demanded: creation::Request<'_>,
        _required_columns: &std::collections::BTreeSet<pbps_model::ColumnName>,
    ) -> Result<Option<Vec<Change>>, DialectError> {
        self.scratch_table_parts(change, ids, functions, needs_complete_shape)
    }

    /// [`Dialect::generated_table_parts`] for the resolver's scratch
    /// reconstruction (DEC-2389.1), which compiles the whole declared
    /// namespace in an order the constraints derive, so every new table is
    /// split into the parts the engine creates one at a time: the bare
    /// table, then each key, default, check and index as a part of its own.
    /// The default is the ordinary split, so an engine that does not
    /// override it reconstructs as before.
    fn scratch_table_parts(
        &self,
        change: &Change,
        ids: &pbps_model::IdsFile,
        functions: &[pbps_model::ModuleId],
        needs_complete_shape: bool,
    ) -> Result<Option<Vec<Change>>, DialectError> {
        self.generated_table_parts(change, ids, functions, needs_complete_shape)
    }

    /// The text of `module` whose names the engine resolves when it creates
    /// the module, so that each must exist first (DEC-2389.2). The default is
    /// the whole definition, the answer of an engine that resolves what a body
    /// names when the body is created. An engine whose routine bodies in some
    /// language resolve nothing until the routine runs answers the text without
    /// that body: a name in it is a late reference, and ordering the module
    /// after it would make a cycle of two routines that call each other, which
    /// the engine creates in either order.
    fn module_creation_text<'a>(&self, module: &'a pbps_model::Module) -> Cow<'a, str> {
        Cow::Borrowed(&module.definition)
    }

    /// A creation-time reference, including OID-alias string literals on
    /// engines that bind them. This is a lexical constraint, not a parser.
    fn generation_may_call(&self, text: &str, name: &str) -> bool {
        self.may_name(text, name)
    }

    /// Whether the edges the scratch route derives only from a name matched in
    /// a text (a call, a table, a type, an index a text mentions) are guesses
    /// that give way where they close a cycle, and the order stated decides
    /// there (DEC-2389.4). `false` says they are not: such an edge is
    /// the engine's need, and a cycle of them is the schedule's named refusal.
    fn scratch_text_edges_are_guesses(&self) -> bool;

    /// [`Dialect::generation_may_call`] for a declared function known by its
    /// full identity, asked of the text of a table's own part (a computed
    /// expression, a default, a check). The default is the leaf-name test
    /// every caller made before this method existed, so an engine that does
    /// not override it is unchanged. An engine whose calls in those texts
    /// are schema-qualified can answer exactly: a function of the same leaf
    /// name in another schema, or a column named like the function, is no
    /// callee. Module bodies may call by a bare name and keep the leaf test.
    fn generation_calls(&self, text: &str, function: &pbps_model::ModuleId) -> bool {
        self.generation_may_call(text, function.name())
    }

    /// The same local-column scan used by the engine's generation recipe.
    /// Expression installation can read a column added later in the declaration
    /// without itself appending a physical column (DEC-1503.2).
    fn generation_may_read_column(&self, text: &str, column: &pbps_model::ColumnName) -> bool {
        self.may_name(text, column.raw())
    }

    /// The first name of `moved` (names a plan adds or renames) that `text`, a
    /// check, an index predicate or an expression key the plan keeps, binds in
    /// the columns `before` or in the columns `after` or that the engine cannot
    /// say it binds, or `None` where none does. A kept text means the same
    /// after the plan only if no moved name is bound in either state: a name
    /// the engine rewrites is the rename's own, and one it does not is
    /// captured by a column that arrives (DEC-3540.1). The default asks
    /// nothing: an engine that has not measured the question says `None`.
    fn rebound_by_moved_names(
        &self,
        _kind: KeptText,
        _text: &str,
        _before: &[&str],
        _after: &[&str],
        _moved: &[&str],
    ) -> Option<Rebound> {
        None
    }

    /// The names `text` may read as columns of `table`, for an engine that
    /// can say. `None` is unknown, and keeps the whole-shape rule every
    /// reader of a split table followed before this method existed: wait for
    /// the first part when only the name is used, otherwise the complete
    /// shape. `Some(names)` makes a reader wait only for the parts of the
    /// columns it names, so a reader of one late column does not wait for
    /// the others. A projection of every column (`*`) is `None`: it reads
    /// them all. The names may over-approximate (every identifier in the
    /// code): a name that is no column of the table matches no part.
    fn generation_column_names(
        &self,
        text: &str,
        table: &pbps_model::TableName,
    ) -> Option<std::collections::BTreeSet<String>>;

    /// The form of a column's name that `generation_column_names` returns, so
    /// that a name the engine may bind to a column compares equal to it. An
    /// engine whose binding follows a collation pbps cannot read offline folds
    /// every name the collation may equate; the default is the lowercase
    /// comparison of an engine that folds only case.
    fn generation_column_key(&self, name: &str) -> String {
        name.to_lowercase()
    }

    /// Whether a consumer may name a table, its row type or its array type.
    /// A positive answer requires the complete creation shape (DEC-1503.4).
    fn generation_names_table(&self, text: &str, table: &pbps_model::TableName) -> bool {
        self.generation_may_call(text, &table.name)
    }

    /// What `text` can name, read once, so that a question asked of the same
    /// text for many names lexes it once (#3623). The contract is one way:
    /// where [`Dialect::generation_may_call`] or [`Dialect::generation_calls`]
    /// says yes the answer's `may_call` says yes, and where
    /// [`Dialect::generation_names_table`] says yes its `may_name_table` says
    /// yes. A `false` is therefore certain and the exact call may be skipped; a
    /// `true` only sends the pair on to the exact call. The default says every
    /// name may be mentioned, so an engine that does not override it asks as it
    /// always did.
    fn generation_names_of(&self, _text: &str) -> Box<dyn TextNames> {
        Box::new(AnyNames)
    }

    /// True only when every reference to this table merely resolves its
    /// relation name. Unknown expression forms require the complete shape.
    fn generation_table_name_only(&self, text: &str, table: &pbps_model::TableName) -> bool;

    /// Whether `text` may name `schema.name`, schema-qualified: the scan
    /// [`may_name`](Dialect::may_name) makes, over the qualified form. For a
    /// function a computed column calls, which SQL Server only calls by a
    /// two-part name, so a function of the same leaf name in another schema
    /// is not taken for it (#1174 review).
    fn may_name_qualified(&self, text: &str, schema: &str, name: &str) -> bool {
        if schema.is_empty() || name.is_empty() {
            return false;
        }
        self.lexicon()
            .names_qualified(text, schema, name, identifier_fold)
    }

    /// The same qualified-name scan, preserving case. Managed names that
    /// differ only by case can coexist only where the fold is not binding
    /// evidence; callers can prefer an exact spelling (DEC-2192.1).
    fn may_name_qualified_exact(&self, text: &str, schema: &str, name: &str) -> bool {
        if schema.is_empty() || name.is_empty() {
            return false;
        }
        self.lexicon()
            .names_qualified(text, schema, name, str::to_owned)
    }

    /// Every two-part name `text` calls in code, undelimited:
    /// `[dbo].[cafe]([a])` is `("dbo", "cafe")`. The names as written, for a
    /// caller that compares them the way the engine binds them, under the
    /// database's collation (#1459): what
    /// [`may_name_qualified`](Dialect::may_name_qualified) folds by text
    /// misses an accent- or width-insensitive match.
    ///
    /// Only a pair an opening parenthesis follows: SQL Server calls a scalar
    /// function by `schema.name(`, so `[geo].Lat`, a property of a spatial
    /// column, calls nothing (#1668 review). A column's method,
    /// `geo.STAsText()`, has that shape too and is reported: SQL Server
    /// rejects it as ambiguous while a function of that name exists (Msg 327,
    /// measured on 17.0).
    fn qualified_calls(&self, text: &str) -> Vec<(String, String)> {
        let lexicon = self.lexicon();
        // The engine's own rule: SQL Server continues a name with `@`, `#`
        // and `$`, so `dbo.cafe#helper` is not `dbo.cafe` (#1668 review).
        let tokens = code_tokens(
            &lexicon.code_only(text),
            &[('[', ']'), ('"', '"')],
            lexicon.identifier_continues,
        );
        tokens
            .windows(4)
            .filter_map(|w| match w {
                [
                    CodeToken::Name(a, _),
                    CodeToken::Dot,
                    CodeToken::Name(b, _),
                    CodeToken::Open,
                ] if !a.is_empty() && !b.is_empty() => Some((a.clone(), b.clone())),
                _ => None,
            })
            .collect()
    }

    /// Whether `text` may name `name` as an identifier: in code, never in a
    /// literal or a comment, ignoring case, and bounded by what cannot
    /// continue an identifier, so `[a]` and `a*2` name `a` and `amount` does
    /// not.
    ///
    /// An over-approximation, as DEC-1316.1's scan is: a function or a field
    /// that shares the name counts too. A false yes costs a second plan; a
    /// false no would cost an apply the engine refuses. Ignoring case is part
    /// of that: under a case-insensitive collation `A2` reads `a2`, and the
    /// engine stores `[a2]` either way (measured on 17.0, #1174).
    ///
    /// A match lies on whole names: a delimited identifier is one name however
    /// much of it looks like several, so `[Order Details Extended]` does not
    /// name `Order Details` (#2436). The scan is [`Lexicon::names`].
    fn may_name(&self, text: &str, name: &str) -> bool {
        self.lexicon().names(text, name)
    }

    /// The comparison form of a module definition (ADR-0002).
    ///
    /// # Why this is normalization and not parsing
    ///
    /// SPEC §8.2's rule stands: the database is the normalizer, and after an
    /// apply the stored text is read back so that both sides of the drift check
    /// live in the engine's own space. This is the *other* comparison — the
    /// declaration against the baseline — where the two texts were written by
    /// different hands and only whitespace and line endings may separate them.
    /// Anything still different after this is re-emitted as `CREATE OR ALTER`,
    /// which is idempotent and lossless: the cost of a false positive is
    /// restating one definition.
    ///
    /// Case is deliberately **kept**. Two definitions differing only in the case
    /// of a keyword are still two different texts to the engine's stored form,
    /// and folding case here would also fold it inside string literals, where
    /// it means something.
    fn normalize_definition(&self, definition: &str) -> String {
        self.lexicon().normalize_definition(definition)
    }

    /// Whether a module read back after a write holds what that write promised.
    /// Engines preserving the body can compare it; deparsed text is outside
    /// SPEC §7.6's promise and cannot be predicted by a lexical normalizer.
    /// Unchanged modules still compare two catalog reads exactly.
    fn module_matches_declaration(&self, wrote: &Module, now: &Module) -> bool {
        // Descriptions belong to declarations; introspection does not keep them.
        wrote.kind == now.kind && wrote.options == now.options && wrote.definition == now.definition
    }

    /// The definition with everything that is not code blanked out, by this
    /// engine's lexis: the text the dependency scan reads (DECISIONS 315).
    fn code_only(&self, definition: &str) -> String {
        self.lexicon().code_only(definition)
    }

    /// Checks whether this dialect supports the features the module uses.
    ///
    /// "No objection" is the honest answer from a dialect
    /// that does not implement modules: `validate` says what it checked, and
    /// this one checked nothing.
    fn validate_module(&self, id: &ModuleId, module: &Module) -> Vec<DialectError>;

    /// [`Dialect::validate_module`] with the whole schema at hand, for what a
    /// module's own declaration cannot say, such as what kind of object a
    /// trigger is on (#3158). The default asks no more than the module alone
    /// does.
    fn validate_module_in_schema(
        &self,
        id: &ModuleId,
        module: &Module,
        _schema: &Schema,
    ) -> Vec<DialectError> {
        self.validate_module(id, module)
    }

    /// Whether a trigger's definition text names the table it is on.
    ///
    /// Where it does, a rename of the table cannot move the declared `on:` by
    /// itself: the text has to change with it, and pbps does not edit SQL text
    /// (DEC-3325.5). `true` leaves the trigger to the
    /// user; a dialect that composes the `ON` clause itself says `false`.
    fn trigger_table_is_in_text(&self) -> bool;

    /// Whether this engine keeps modules of `kind` in the same namespace as
    /// tables, so that a table and a module may not share a name.
    ///
    /// Measured on PostgreSQL 18 (ADR-0009 §1): `CREATE VIEW app.customer`
    /// over a table `app.customer` fails, and `CREATE FUNCTION app.customer(int)`
    /// succeeds — views live in `pg_class` with tables, routines live in
    /// `pg_proc`. On SQL Server every kind shares `sys.objects`, so it answers
    /// `true` for every kind.
    fn shares_namespace_with_tables(&self, kind: ModuleKind) -> bool;

    /// Whether this engine keeps one namespace for the names of all triggers,
    /// whichever table each is on, so that two declared triggers may not share a
    /// name. Names are compared by [`Dialect::fold_ident`].
    ///
    /// PostgreSQL and SQL Server answer "no": PostgreSQL keeps a trigger's name per table, and on
    /// SQL Server a trigger is an object of its table's schema, which the rule
    /// of [`Dialect::shares_namespace_with_tables`] already holds. SQLite
    /// keeps one namespace for them in the whole database (measured, #3093).
    fn trigger_names_are_database_wide(&self) -> bool;

    /// Whether this engine lets modules of `kind` overload — several objects
    /// of one name, told apart by their argument types.
    ///
    /// SQL Server answers "no" for every kind: a
    /// declared signature there names an object the engine cannot have, so
    /// `check_module_names` refuses it rather than emitting a `DROP` the
    /// engine would not parse.
    fn overloads(&self, kind: ModuleKind) -> bool;

    /// Whether this engine keeps an index — and the index that backs an
    /// explicitly named primary key or unique constraint — in the schema's
    /// **relation** namespace, alongside tables, views and sequences, so that
    /// two tables in one schema may not declare an index of one name, and an
    /// index may not be named after a table.
    ///
    /// Measured on PostgreSQL 18.6 (issue #176):
    ///
    /// ```text
    /// CREATE TABLE r2.t1 (n int); CREATE TABLE r2.t2 (n int);
    /// CREATE INDEX ix_n ON r2.t1 (n);
    /// CREATE INDEX ix_n ON r2.t2 (n);        -> ERROR: relation "ix_n" already exists
    ///
    /// CREATE TABLE coll.t1 (n int, CONSTRAINT ix_n PRIMARY KEY (n));
    /// CREATE INDEX ix_n ON coll.t2 (n);      -> ERROR: relation "ix_n" already exists
    ///
    /// ALTER TABLE coll.t1 ADD CONSTRAINT t2 UNIQUE (n);
    ///                                         -> ERROR: relation "t2" already exists
    /// ```
    ///
    /// A primary key or unique constraint is in this question because a named
    /// one is backed by an index of that name; a check or foreign-key
    /// constraint is not backed by an index and stays out of it — those are
    /// per-table, which is issue #179's subject.
    ///
    /// This is the second place the two engines' namespaces differ (the first
    /// is routines against tables, ADR-0009 §1): on SQL Server an index name
    /// only has to be unique per table, so the same declaration is valid
    /// there, so SQL Server answers `false`.
    /// Tables and views also occupy a per-schema type namespace.
    fn relations_have_row_types(&self) -> bool;

    fn indexes_share_namespace_with_tables(&self) -> bool;

    /// Whether this engine keeps constraint names in one namespace per schema
    /// with tables, views, routines and triggers, so that two tables may not
    /// declare constraints of one name (issue #496).
    ///
    /// SQL Server does: every primary key, unique, check, foreign-key and
    /// default constraint is a row in `sys.objects`, whose names are unique
    /// per schema. Measured on 17.0.4075.5, each of these is refused (Msg 1750
    /// after Msg 2714, or 2714 alone for a table):
    ///
    /// ```text
    /// CREATE TABLE app.a (id int CONSTRAINT c CHECK (id > 0));
    /// CREATE TABLE app.b (id int CONSTRAINT c CHECK (id > 0));        -- check vs check
    /// CREATE TABLE app.b (pid int CONSTRAINT c REFERENCES app.p(id)); -- foreign key vs check
    /// CREATE TABLE app.b (id int CONSTRAINT t PRIMARY KEY);           -- beside a table `app.t`
    /// CREATE TABLE app.b (id int CONSTRAINT v UNIQUE);                -- beside a view `app.v`
    /// CREATE TABLE app.b (id int CONSTRAINT p CHECK (id > 0));        -- beside a procedure, a
    ///                                                                  -- function or a trigger
    /// ```
    ///
    /// while `CREATE INDEX c ON app.b (id)` beside that check, and the same
    /// check name in another schema, are both accepted, so SQL Server answers
    /// `true`. PostgreSQL keeps a check or foreign-key name per table and puts
    /// only the index behind a key in its relation namespace, which
    /// [`Dialect::indexes_share_namespace_with_tables`] already covers.
    fn constraints_share_namespace_with_tables(&self) -> bool;

    /// Whether a named primary-key, unique or exclusion constraint also creates
    /// an index bearing that constraint's name.
    ///
    /// True on PostgreSQL (an index of that name in `pg_class`, sharing the
    /// schema's relation namespace) and on SQL Server (a backing index of that
    /// name in `sys.indexes`, per table). False on SQLite, where `CONSTRAINT k
    /// PRIMARY KEY` / `UNIQUE` creates `sqlite_autoindex_<table>_N` and no
    /// `sqlite_schema` entry named `k`, so a table, view or index named `k`
    /// coexists with it.
    fn keys_claim_index_name(&self) -> bool;

    /// The stem and retry a copy's name `name` would be: retry 0 for the name a
    /// copy tries first, `n` for its `n`th, where that is taken; none for a
    /// name no copy takes. Which one a copy takes depends on every name its
    /// schema holds, so a caller asks [`Dialect::partition_copy_names`] of the
    /// names its schema's would be. None is right for an engine
    /// that copies nothing onto a partition.
    fn partition_copy_retry<'n>(&self, name: &'n str) -> Option<(&'n str, usize)>;

    /// Of `asked`, the retries of each stem [`Dialect::partition_copy_retry`]
    /// reads a schema's names as, the names this engine's copy of `copy` on the
    /// partition `leaf` takes at one of them (DEC-3108.1): no other name, so
    /// its cost follows the names asked of it, never every retry of the schema.
    fn partition_copy_names(
        &self,
        leaf: &TableName,
        copy: &PartitionCopy<'_>,
        asked: &BTreeMap<&str, BTreeSet<usize>>,
    ) -> Vec<String>;

    /// The names this engine gives `table`'s constraints itself, which no
    /// declaration spells and which still take a name where constraints share
    /// the schema's namespace: SQL Server's generated default constraints. A
    /// table moved to another schema carries them out of its source schema
    /// (review of #1346). None is right for an engine that names
    /// nothing on its own there.
    fn generated_constraint_names(
        &self,
        name: &TableName,
        table: &Table,
    ) -> Vec<pbps_model::ObjectLocalName>;

    /// The relations this engine creates with `table` under names it
    /// generates itself, as `(name, what it is)`: no declaration names them,
    /// yet each takes a name in the schema's relation namespace (#465,
    /// DEC-465.1).
    ///
    /// Asked by [`check_index_names`] only where
    /// [`Dialect::indexes_share_namespace_with_tables`] says the namespace is
    /// shared; none is right for an engine where it is not.
    fn implicit_relation_names(&self, name: &TableName, table: &Table) -> Vec<ImplicitRelation>;

    /// Diagnostic names include the sources retained beside rejected columns.
    fn implicit_relation_names_with_sources(
        &self,
        name: &TableName,
        table: &Table,
        _sources: pbps_model::diagnostic::ColumnSources<'_>,
    ) -> Vec<ImplicitRelation> {
        self.implicit_relation_names(name, table)
    }

    /// The name of the sequence `table`'s `column` owns (#1631, DEC-1631.1):
    /// the one `sequence` holds, or the one this engine generates where it
    /// holds none. Two reads of one sequence compare by it, because a rename
    /// of the column or the table changes the generated name and not the
    /// sequence's. The default, the held name, is right for an engine that
    /// generates none: no other engine holds an owned sequence.
    fn owned_sequence_name(
        &self,
        _table: &TableName,
        _column: &str,
        sequence: &pbps_model::OwnedSequence,
    ) -> Option<String> {
        sequence.name.clone()
    }

    /// First-choice catalog name this engine generates for an unnamed primary
    /// key's backing index on `table`, when index names share the relation
    /// namespace. `None` on engines where no name is chosen there.
    fn unnamed_primary_key_name(&self, table: &TableName) -> Option<String>;

    /// For each key of an index or an exclusion constraint that the declaration
    /// gives no operator class and the engine, having built it, read back on a
    /// class that must be named (DEC-3296.1): why, and the class. The caller
    /// writes the class as the declaration spells it, which is the format's to
    /// quote, not the engine's. `declared` and `stored` are the keys of one
    /// object, in order. Empty on an engine whose default class is never named,
    /// and for the pairs this engine does not recognise.
    fn unnamed_default_class(
        &self,
        method: pbps_model::IndexMethod,
        declared: &[&pbps_model::IndexColumn],
        stored: &[&pbps_model::IndexColumn],
    ) -> Vec<UnnamedDefaultClass>;

    /// First-choice catalog name this engine generates for an identity column's
    /// sequence on `table.column`, when sequences share the relation namespace.
    fn identity_sequence_name(&self, table: &TableName, column: &str) -> Option<String>;

    /// First-choice companion type names this engine creates alongside an
    /// arriving relation or type (for example a row/element type's array type).
    /// Empty on engines that create no companion type.
    fn companion_type_names(&self, name: &pbps_model::ObjectName) -> Vec<pbps_model::ObjectName>;

    /// The default calling an owned sequence, for a partition taking its
    /// parent's default back (DEC-2218.1). The dialect owns both the name
    /// and the expression; the differ must not invent either. Engines that
    /// hold no owned sequence refuse rather than silently dropping it.
    fn owned_sequence_default(
        &self,
        _table: &TableName,
        _column: &str,
        _sequence: &pbps_model::OwnedSequence,
    ) -> Result<String, DialectError> {
        Err(DialectError::Unsupported {
            dialect: self.name(),
            feature: "an owned sequence default".into(),
        })
    }

    /// Whether a module is also a constraint under its own name in its
    /// schema, which a retry that yields to constraints finds taken (#1112):
    /// PostgreSQL's constraint trigger has a `pg_constraint` row. None is
    /// right for an engine whose modules are never constraints.
    fn declares_a_constraint(&self, module: &Module) -> bool;

    /// Whether a trigger declared on a partitioned table is cloned onto each
    /// of its partitions under its own name (#1632): PostgreSQL's row
    /// trigger is. None is right for an engine without
    /// partitions.
    fn clones_to_partitions(&self, trigger: &Module) -> bool;

    /// The name the engine falls back to for each of
    /// [`Dialect::implicit_relation_names`], in the same order, when its first
    /// choice is taken and this is its `suffix`-th retry (#987). Two tables
    /// whose generated names meet do not fail: the engine suffixes the later
    /// one, and which one is later is the plan's order. A declared name equal
    /// to a fallback is the same order dependence as one equal to the first
    /// choice. None is right where there are no first choices. Fixed declared
    /// sequence names are claimed separately; they have no fallback.
    fn implicit_relation_fallbacks(
        &self,
        name: &TableName,
        table: &Table,
        suffix: u32,
    ) -> Vec<String>;

    /// Keep retries aligned with the diagnostic first-choice claimant list.
    fn implicit_relation_fallbacks_with_sources(
        &self,
        name: &TableName,
        table: &Table,
        suffix: u32,
        _sources: pbps_model::diagnostic::ColumnSources<'_>,
    ) -> Vec<String> {
        self.implicit_relation_fallbacks(name, table, suffix)
    }

    /// Where `to` sits on the path a bare name in a definition in `from` is
    /// looked up along, or `None` where it is not on that path at all
    /// (DECISIONS 317).
    ///
    /// A rank rather than a yes, because the engine resolves a bare name in
    /// the **first** schema of the path that holds one: two declared modules
    /// of the same bare name are not two candidates, and an edge to the
    /// worse-placed one is invented.
    ///
    /// `Some(0)` everywhere is the honest answer from a
    /// dialect that has not measured its engine's rule: every schema on an
    /// equal footing, an edge too many in the direction the scan has always
    /// erred, and never an edge too few.
    fn bare_name_rank(&self, from: &str, to: &str) -> Option<usize>;

    /// Unchanged modules whose binding can move when this plan introduces
    /// names on their write path. The differ adds these as ordinary typed
    /// alterations before risk classification and dependency ordering, so
    /// approval and connected rebuild guards cover them too (DECISIONS 422).
    /// Dialects without this binding rule return no additional alterations.
    fn rebound_modules(
        &self,
        declared: &Schema,
        arriving: &[ModuleId],
        already_changed: &BTreeSet<ModuleId>,
    ) -> BTreeSet<ModuleId>;

    /// The modules the engine will not let this plan's changes stand beside,
    /// because they are bound to what a change alters, drops or renames
    /// (SQL Server's `WITH SCHEMABINDING`, DEC-2329.1). Each must be dropped
    /// before the change and created again after it.
    ///
    /// Only ids the base and the declarations both hold: a module the plan
    /// already drops or creates needs nothing more. The differ answers with a
    /// `DropModule` and a `CreateModule` in place of any `AlterModule`, and
    /// the class ranks (drops first, creates last) do the bracketing; no
    /// pass or tie-break is involved. Dialects without a binding return none.
    fn schema_bound_teardown(
        &self,
        base: &Schema,
        declared: &Schema,
        changes: &[Change],
    ) -> BTreeSet<ModuleId>;

    /// The modules this plan keeps that would be left naming something it
    /// removes, on an engine that accepts such a change and fails later. The
    /// differ refuses the plan for each. Dialects whose engine refuses or
    /// follows such a change return none.
    ///
    /// An `Err` says why the question could not be asked, and the differ
    /// refuses the plan with it: no answer is not an empty one (DEC-3171.1).
    fn stale_names(
        &self,
        base: &Schema,
        declared: &Schema,
        changes: &[Change],
    ) -> Result<Vec<StaleName>, String>;

    /// Whether a plan that drops a trigger and creates one of the same name on
    /// the same table restates it, so that the drop destroys nothing and is not
    /// gated. "No" makes every module drop `destructive`.
    fn ungates_a_restated_trigger(&self) -> bool;

    /// This argument type as the engine spells it *in a routine's identity*.
    ///
    /// Deliberately not [`Dialect::normalize_type`], and deliberately not over
    /// a [`ColumnType`] at all. Measured on PostgreSQL 18.6 (ADR-0009 §1):
    ///
    /// - `f(varchar(10))` and `f(varchar(20))` are one function, identified as
    ///   `f(character varying)` — the engine discards type modifiers when it
    ///   identifies a routine and keeps them when it types a column, so reusing
    ///   the column normalizer would key one engine object as two modules and
    ///   every `DROP` and `GRANT` the plan emitted would name a signature the
    ///   engine resolves to something else; and
    /// - an identity holds spellings a column type cannot — `"char"`,
    ///   `integer[]`, a schema-qualified domain — which is why
    ///   [`pbps_model::RoutineArg`] carries text and this returns text.
    ///
    /// The default reads the argument as a column type and spells it that way
    /// where it can, and leaves it alone where it cannot. That is right for a
    /// dialect whose routine arguments *are* column types — SQL Server's are,
    /// and `dbo.f(int)` declared against `dbo.f(integer)` read back is one
    /// routine there, which is the case this default exists to keep — and it
    /// cannot damage the spellings a column type has no room for, because
    /// those do not parse as one and come back unchanged.
    ///
    /// A dialect whose identities are not column types overrides it.
    fn normalize_routine_arg(&self, arg: &RoutineArg) -> Result<RoutineArg, DialectError> {
        let Ok(ty) = arg.raw().parse::<ColumnType>() else {
            return Ok(arg.clone());
        };
        // A schema-qualified name reads as a type reference since #1523, which
        // a column normalizer refuses. A routine argument naming a user-defined
        // type was never a column type, and comes back unchanged, as it did
        // when it did not parse at all.
        if ty.type_ref().is_some() {
            return Ok(arg.clone());
        }
        let spelled = self.normalize_type(&ty)?;
        spelled
            .raw()
            .to_string()
            .parse()
            .map_err(|_| DialectError::Unsupported {
                dialect: self.name(),
                feature: format!(
                    "`{spelled}` as a routine argument type",
                    spelled = spelled.shown(),
                ),
            })
    }

    /// Whether this engine's roles are the tool's to create, rename and drop
    /// (ADR-0010 §3).
    ///
    /// SQL Server's database role lives inside the one database the tool is
    /// connected to, so ADR-0005 manages its existence, and it answers
    /// `true`. A PostgreSQL role is a cluster object — visible from, and
    /// granted in, every database of the cluster — and a tool whose blast
    /// radius is one database must not own an object whose blast radius is
    /// the cluster; that dialect answers `false`, and on it a declared role
    /// the cluster lacks is refused by `plan --db` with the `CREATE ROLE` to
    /// run by hand, while `drop-role` revokes the declared grants and leaves
    /// the `DROP ROLE` to a human (DECISIONS 211). Grants are managed either
    /// way: this is about the principal, not what it holds.
    fn manages_roles(&self) -> bool;

    /// Whether a column's numbering source, an identity or an owned
    /// sequence, is added, removed, retuned or converted in place (#1889,
    /// DEC-1889.1). SQL Server has no `ALTER` for an identity, and a change
    /// to one is refused there (DECISIONS 5).
    fn changes_numbering(&self) -> bool;

    /// Whether the engine refuses to drop the last ordinary column of a table
    /// (SQLite: "no other columns exist"; SQL Server: Msg 4923). A plan that
    /// replaces every column of a table then adds a column before it drops the
    /// last one (#2963, DEC-2963.1). PostgreSQL allows a table with no column,
    /// so its plans keep the order they have always had.
    fn refuses_dropping_last_column(&self) -> bool;

    /// The [`ModuleEdit`](pbps_model::ModuleEdit) this engine's module edits
    /// are: what the differ records on every `AlterModule` it builds.
    ///
    /// SQL Server's `AlterModule` is `CREATE OR ALTER`, the grant-preserving
    /// path ADR-0002 chose it for, so it answers `Replace`. On
    /// PostgreSQL every module edit is a `DROP` and a `CREATE` (ADR-0009 §3):
    /// the object arrives with no ACL at all, so a grant that would otherwise
    /// read as unchanged has to be written into the plan again (#248). SQLite
    /// answers `Replace` too: its view edit is a drop and a create inside one
    /// operation, ordered as a replacement because no grant, comment or
    /// dependent identity is bound to a view. That is an ordering answer, not a
    /// promise that SQLite keeps what is attached: an `INSTEAD OF` trigger goes
    /// with its view, and the SQLite inventory puts a declared one back and
    /// refuses an undeclared one (DEC-3438.1).
    ///
    /// A decision about one change reads that change's `edit`. This is asked
    /// only where no change holds the answer: by the differ, which builds the
    /// change, and by the scheduler choosing the route of a whole plan; and by
    /// saved-plan admission, which checks the answer a file holds.
    fn module_edit(&self) -> pbps_model::ModuleEdit;

    /// Whether an engine whose module edit is a rebuild may still replace a
    /// module of this kind where it stands, once a connected plan has proved
    /// that one edit safe (#3438). Saved-plan admission asks, so that a `Replace`
    /// the engine cannot perform is refused from the file.
    ///
    /// `false` makes the edit [`Dialect::module_edit`] always.
    fn replaces_proven_modules(&self, kind: pbps_model::ModuleKind) -> bool;

    /// Whether an `AlterModule` of this kind changes the object in place, with
    /// no drop. SQL Server's `CREATE OR ALTER` does, for every kind it has.
    ///
    /// `false` makes a module change a drop and a create.
    /// That is PostgreSQL's way (ADR-0009 §3) and SQLite's for a view, which
    /// has no `ALTER VIEW`. A refusal about the objects that depend on a
    /// module states its reason from this answer and from whether the plan
    /// drops the module (DEC-2563.14).
    fn alters_modules_in_place(&self, kind: pbps_model::ModuleKind) -> bool;

    /// Whether pbps rebuilds a table on this engine: builds its replacement
    /// beside it, copies the rows across and retires the source (the approved
    /// rewrite `pbps rebuild-table` records).
    ///
    /// The question is what this crate's recipes cover, not what the engine
    /// could be made to do. On `false`, neutral code
    /// refuses `rebuild-table`, refuses to plan or replay a rebuild, and
    /// refuses a rebuild record found in the files, which on such an engine
    /// was edited in by hand and is not read as history. Answering `true` is
    /// the engine's promise that every one of those paths has a recipe for it.
    fn rebuilds_tables(&self) -> bool;

    /// Whether the engine has no statement for `change`, so that the table it
    /// changes has to be written again: built beside the old one, filled, and
    /// put in its place (SQLite, DEC-2950.29). The differ plans such a table as
    /// one rebuild and folds the change into it.
    ///
    /// `false` is every other engine's answer: it changes a column's type,
    /// a key or a default in place. The question is about the change alone. A
    /// caller that sees the whole plan decides what the plan adds to it, as a
    /// foreign key on a table the same plan creates, which needs no rebuild.
    fn needs_table_rebuild(&self, change: &Change) -> bool;

    /// What the rebuild's copy does with `change`, an added column that needs
    /// the rebuild only because of what it holds or its default, so that the
    /// rebuild writes it beside the rest: asking again with the column nullable
    /// and with no default says no (SQLite, DEC-3544.5, DEC-3544.6). `None` for
    /// any other change. `after` is the table as the rebuild writes it, where
    /// the asker has it (the emitter, the plan's notes); the differ, which is
    /// making the rebuild, passes `None` and asks only whether there is an
    /// answer. One function for the three, so that they cannot disagree.
    fn rebuild_writes_added_column(
        &self,
        _change: &Change,
        _after: Option<&pbps_model::Table>,
    ) -> Option<AddedByRebuild> {
        None
    }

    /// Why no rebuild is planned for `change`, which the engine has no statement
    /// for either: the engine's own refusal and what a rebuild would do to the
    /// table's readers, in words that name no route (SQLite, DEC-3544.10). `None`
    /// for any change a statement or a rebuild does. The differ refuses exactly
    /// the changes this answers for, in these words, so that what is refused,
    /// what the refusal says and the dialect's own refusal cannot drift apart.
    fn no_rebuild_reason(&self, _change: &Change) -> Option<String> {
        None
    }

    /// The stored definition `stored` of a table with each column of `retypes`
    /// declared as asked, where the engine can write that text in place of the
    /// old one with no stored value moving (SQLite, #3485). The differ asks it
    /// to plan a table's retypes as that edit, and the emitter asks again for
    /// the text it writes; each asks once a table. `None` is that
    /// one of them cannot be written so.
    fn retype_stored(&self, stored: &str, retypes: &[pbps_model::StoredRetype]) -> Option<String>;

    /// The column of `table` that is its rowid, where the engine has such a
    /// thing: the number each row is stored under. The differ asks it of both
    /// sides of a table rebuild ([`pbps_model::RowidColumns`]). `None` on an
    /// engine without one.
    fn rowid_column<'t>(&self, table: &'t Table) -> Option<&'t pbps_model::ColumnName>;

    /// Whether a rebuild of its table performs `change`, as a part of it that
    /// writes no statement of its own where it stands behind the rebuild. The
    /// differ asks it to put every such change of a rebuilt table there. `false`
    /// on every engine that rebuilds no table.
    fn rebuild_performs(&self, change: &Change) -> bool;

    /// For each change of a plan, the position of the rebuild it is a part of,
    /// when the engine rebuilds tables and that change is one it performs, which
    /// writes no statement of its own. `None` for every change of
    /// every other engine and for every other change. A plan listing asks it to
    /// say so, and the differ to see that no part stands apart. Answered for the
    /// whole plan at once, so that asking costs one pass over it.
    fn rebuild_heads(&self, changes: &[pbps_model::PlannedChange]) -> Vec<Option<usize>>;

    /// Whether a foreign key is bound to the index that backs its parent's key,
    /// so that dropping or replacing that key takes the foreign key down with it
    /// and the plan must drop and add it again (#2950, DEC-2950.43). PostgreSQL and
    /// SQL Server answer `true`. SQLite binds a key by the parent's column names when it is used,
    /// and says what it cannot bind when the file is checked, so it answers
    /// `false`.
    fn binds_foreign_keys_to_an_index(&self) -> bool;

    /// Whether this engine has installable extension packages that a
    /// declaration can name (`extensions:` in the files).
    ///
    /// On `false`, a declared extension is refused
    /// as unsupported on the engine. Where it answers `true`, a package is a
    /// prerequisite that `plan` and `apply` check (and, behind an approval,
    /// install), never an object bootstrap builds: bootstrap's check that the
    /// database is empty does not count one.
    fn has_extensions(&self) -> bool;

    /// Whether pbps manages row-level security on this engine: per-row
    /// policies on a table, and the flags that turn them on.
    ///
    /// The question is what pbps declares and plans, not whether the engine
    /// has the feature: SQL Server has security policies and answers `false`,
    /// because nothing here reads or writes them. Neutral code then
    /// refuses a policy or a flag on any table and plans no policy
    /// release. Where it answers `true`, a policy depends on the columns its
    /// expressions name, so a change to one of those columns releases the
    /// policy first and restores it after, from the catalog's dependents.
    fn manages_row_security(&self) -> bool;

    /// Whether a plan on this engine can put a check back around a rebuilt
    /// routine without validating the rows already there, as
    /// `revalidate: skip` asks (DEC-2563.13).
    ///
    /// On `false`, neutral code refuses the key by name
    /// rather than reading it and validating anyway, and the plan does not
    /// offer it beside a put-back check (DEC-2563.14). Where it answers
    /// `true`, the emitter adds such a check unvalidated.
    fn puts_checks_back_unvalidated(&self) -> bool;

    /// Whether this engine can hold a dependency on an object in another
    /// database, which the files declare under `dependencies:`.
    ///
    /// On `false`, neutral code refuses a declared
    /// dependency as supported only where the engine has them. Where it
    /// answers `true`, each column of a declared dependency is checked
    /// against the engine's types.
    fn has_cross_database_dependencies(&self) -> bool;

    /// Whether this engine reads a string literal in an expression as the
    /// name of a relation (PostgreSQL's `'s.t'::regclass`), so that an
    /// expression can name a relation that the plan creates only after it.
    ///
    /// `false` says a literal is data, and the ordering
    /// check for a relation named too early has nothing to look for. Where
    /// it answers `true`, `bootstrap` and a connected plan refuse such an
    /// expression with the two-plan remedy before any script is written,
    /// rather than leaving the engine to roll the statement back.
    fn names_relations_in_literals(&self) -> bool;

    /// Whether a filter on an index can bind something when the index is
    /// created (a PostgreSQL partial-index predicate may call a function). A
    /// SQL Server filtered index predicate binds only its own table's
    /// columns, so its index is no binding surface (DEC-2143.2).
    fn filter_binds_expression(&self) -> bool;

    /// Whether a name an object in schema `from` calls without a schema can
    /// resolve to an object in schema `to`: its own schema, and on an engine
    /// with a configured write path the schemas that path searches. The
    /// resolver takes routines of one name that such a call reaches for
    /// candidates of each other (DEC-3222.1).
    fn name_reaches(&self, from: &str, to: &str) -> bool {
        from == to
    }

    /// Whether a name the engine bound to a target of catalog class `bound`
    /// could bind a same-named object of class `other` instead: on
    /// PostgreSQL, `t(x)` casts to a type `t` until a routine `t` fits it.
    /// The resolver takes a departing routine for a candidate of such a
    /// target (DEC-3222.1). Every other engine answers for its own class.
    fn may_bind_instead(&self, bound: &str, other: &str) -> bool {
        bound == other
    }

    /// Whether a binding the engine recorded, by the tag of the node that
    /// holds the reference and the path to the field, was chosen by looking
    /// a name up. On PostgreSQL a function call's result type is recorded
    /// too, though no lookup chose it, and a same-named routine cannot
    /// displace it. The resolver reads only such bindings as calls of a
    /// departing routine's overloads (DEC-3222.1). Every other engine takes
    /// each binding for a lookup.
    fn resolved_by_name(&self, node: &str, path: &[String]) -> bool;

    /// Whether this engine compares two names it holds by their exact
    /// spelling, so that two different spellings are never one name (#1964,
    /// DEC-1964.1). PostgreSQL's identifiers are compared byte for byte once
    /// quoted, and pbps quotes every one. SQL Server compares them under the
    /// database's collation, which only its catalog knows: its "no"
    /// leaves that a catalog fact, and a check without it is skipped.
    fn compares_names_exactly(&self) -> bool;

    /// What only this engine knows about a step's effects, beside the
    /// portable ones `pbps_model::operation::effects` reads from the payload
    /// (#1776 slice S1b-i, DEC-1954.3): a requirement its catalog enforces
    /// (SQL Server's 3729: a function cannot be altered while a computed
    /// column calls it), or a write its statement makes beyond its change (a
    /// parent's `SET DEFAULT` reaching its partitions).
    ///
    /// Symbolic clauses may name membership at this operation rather than
    /// enumerating a union of endpoint children (DEC-2296.1). Order resolves
    /// their property versions and transfers; this hook stays operation-local.
    /// Shipping partition producers remain guarded until their integration.
    ///
    /// Pure, like the rest of the dialect: it reads the step's payload and
    /// the two snapshots, and runs no query. Optional catalog facts refine
    /// identifier equality, not dependency discovery (DEC-2221.1). Dependencies
    /// read from the catalog still belong to the `Catalog` edge source.
    /// An engine with nothing to add answers the empty effects.
    fn engine_effects(
        &self,
        op: &pbps_model::operation::Operation,
        owners: &dyn pbps_model::operation::Owners,
        before: pbps_model::operation::Snapshot<'_>,
        after: pbps_model::operation::Snapshot<'_>,
        catalog: Option<&slots::CatalogFacts>,
        captured: &pbps_model::operation::Captured,
    ) -> Result<pbps_model::operation::Effects, pbps_model::operation::OwnerError>;

    /// Names a step's own expression text reads that the portable
    /// description does not list. Slot replay and the order's name edges read
    /// these with the portable reads, so a step that installs text naming a
    /// column waits for that name's claim and is refused before it. An
    /// engine with nothing to add reads nothing beyond the portable description.
    fn expression_reads(
        &self,
        op: &pbps_model::operation::Operation,
        owners: &dyn pbps_model::operation::Owners,
    ) -> Result<Vec<pbps_model::operation::Named>, pbps_model::operation::OwnerError>;

    /// Project opening expression inputs for the operations' retirement scope,
    /// and for every consumer they bind to or unbind from an opening input. A
    /// consumer left out is one that holds nothing. An unread entry blocks a
    /// retirement because no reverse index can establish which input it still
    /// holds, and blocks that consumer's own bind, unbind and end.
    ///
    /// Only the producer knows where a consumer's inputs can lie: a foreign
    /// key holds a key on another table. Return `Incomplete` with `within` to
    /// scope an unread consumer to those tables. Without a scope it blocks
    /// every retirement, and a scoped one still blocks the retirement of
    /// anything that lies on no table.
    ///
    /// The default reads nothing, so it fails closed unless the caller
    /// supplied the evidence: an empty map would say no consumer holds any
    /// input. Only the final check of a plan that states lifetimes asks.
    fn opening_bindings(
        &self,
        _operations: &[pbps_model::operation::Operation],
        _before: pbps_model::operation::Snapshot<'_>,
        _after: pbps_model::operation::Snapshot<'_>,
        _owners: &dyn pbps_model::operation::Owners,
        evidence: Option<&pbps_model::operation::OpeningBindings>,
    ) -> Result<pbps_model::operation::OpeningBindings, pbps_model::operation::BindingReadError>
    {
        evidence
            .cloned()
            .ok_or(pbps_model::operation::BindingReadError::NotRead)
    }

    /// Operation-local membership clauses over the analysis's shared lineage.
    #[allow(clippy::too_many_arguments)]
    fn symbolic_effects(
        &self,
        op: &pbps_model::operation::Operation,
        owners: &dyn pbps_model::operation::Owners,
        before: pbps_model::operation::Snapshot<'_>,
        after: pbps_model::operation::Snapshot<'_>,
        facts: &pbps_model::operation::symbolic::Facts,
        lineage: &pbps_model::operation::Lineage,
    ) -> Result<pbps_model::operation::Effects, pbps_model::operation::OwnerError>;

    /// Complete a transfer's merge over intermediate declared values too.
    fn transfer_policy(
        &self,
        transfer: &pbps_model::operation::symbolic::Transfer,
        _parents: &[pbps_model::operation::symbolic::Value],
        _candidates: &[pbps_model::operation::symbolic::Value],
    ) -> Result<pbps_model::operation::symbolic::TransferPolicy, String> {
        Ok(transfer.policy.clone())
    }

    /// Pure, normalized property facts for the partition families a plan
    /// moves, from the two snapshots and what the connected seam read of the
    /// baseline's stored columns. Known absence and unread facts stay
    /// distinct. An engine without families answers none.
    fn symbolic_facts(
        &self,
        before: pbps_model::operation::Snapshot<'_>,
        after: pbps_model::operation::Snapshot<'_>,
        stored: &pbps_model::operation::MembershipCatalog,
    ) -> pbps_model::operation::symbolic::Facts;

    /// Whether a routine this engine creates arrives executable by every
    /// principal in it (ADR-0010 §5, DECISIONS 371).
    ///
    /// PostgreSQL's `acldefault` for a function includes `EXECUTE` to
    /// `PUBLIC`, so a `SECURITY DEFINER` routine is callable — with its
    /// owner's privileges — by anyone who can reach its schema the moment the
    /// `CREATE` commits. SQL Server grants no principal `EXECUTE` on a
    /// procedure it creates, and its `public` is an ordinary database role
    /// rather than the engine's default, so it answers `false` and
    /// [`pbps_model::GrantChange::PublicExecution`] is never built for it.
    ///
    /// What the differ does with a `true` is take the default away as part of
    /// creating the routine, unless the declaration opts back in
    /// (`pbps_model::PublicExecute`). It is a property of the *engine* and not
    /// a policy knob: a dialect answering `false` while its engine grants the
    /// default would be the silent wrong answer this whole issue is about.
    fn creates_public_executable_routines(&self) -> bool;

    /// Checks whether this dialect can express the role and its grants
    /// (ADR-0005). "No objection" is the honest answer from a dialect that does
    /// not implement roles, as for modules. The schema is there
    /// so a grant can be checked against what its target *is*: which
    /// permissions apply to a table, a procedure or a function is the engine's
    /// rule, and a `GRANT` the engine refuses would fail an apply after the
    /// changes before it had run.
    fn validate_role(
        &self,
        name: &pbps_model::RoleName,
        role: &Role,
        schema: &Schema,
    ) -> Vec<DialectError>;

    /// Shared type definitions have no lifecycle operations in slice one.
    fn validate_type(
        &self,
        _name: &pbps_model::TypeRef,
        _definition: &pbps_model::ManagedType,
    ) -> Vec<DialectError> {
        vec![DialectError::Unsupported {
            dialect: self.name(),
            feature: "declared enum and domain types".into(),
        }]
    }

    /// Text search configurations and dictionaries (#2728). A dialect with no such
    /// objects refuses the declaration by name; `schema` is the whole project, so a
    /// mapping can be checked against the dictionaries it declares.
    fn validate_search(
        &self,
        _name: &pbps_model::SearchRef,
        _definition: &pbps_model::SearchObject,
        _schema: &Schema,
    ) -> Vec<DialectError> {
        vec![DialectError::Unsupported {
            dialect: self.name(),
            feature: "declared text search configurations and dictionaries".into(),
        }]
    }

    /// Standalone sequences (#2721). A dialect that does not hold them refuses the
    /// declaration by name; `schema` is the whole project, so the name can be checked against
    /// the tables and views that share its namespace.
    fn validate_sequence(
        &self,
        _name: &pbps_model::ObjectName,
        _definition: &pbps_model::Sequence,
        _schema: &Schema,
    ) -> Vec<DialectError> {
        vec![DialectError::Unsupported {
            dialect: self.name(),
            feature: "declared standalone sequences".into(),
        }]
    }

    /// Checks whether this dialect supports the features the table uses.
    ///
    /// Returns every problem rather than the first one — the user should see
    /// everything that needs fixing in one pass.
    fn validate_table(&self, name: &TableName, table: &Table) -> Vec<DialectError>;

    /// Diagnose rejected source combinations without admitting them to a
    /// `Column`. The loader's recovery tree keeps these sources beside the
    /// column metadata; ordinary planning always uses `validate_table`.
    fn validate_table_sources(
        &self,
        name: &TableName,
        table: &Table,
        sources: pbps_model::diagnostic::ColumnSources<'_>,
    ) -> Vec<DialectError> {
        let mut found = self.validate_table(name, table);
        for column in sources.conflicted_columns() {
            found.push(DialectError::Invalid {
                dialect: self.name(),
                message: format!(
                    "column `{column}` can have only one of default, identity, a `serial` type or generated",
                    column = column.shown(),
                ),
            });
        }
        found
    }

    /// As [`Dialect::validate_table_sources`], for a table of `schema`, whose
    /// declared types a check can then look a reference up in (DEC-2346.1). A
    /// dialect with no check that needs them keeps the default.
    fn validate_table_in_schema(
        &self,
        name: &TableName,
        table: &Table,
        sources: pbps_model::diagnostic::ColumnSources<'_>,
        _schema: &Schema,
    ) -> Vec<DialectError> {
        self.validate_table_sources(name, table, sources)
    }

    /// The key carried as proof that an attach can use its staged scan CHECK.
    /// An empty key keeps the ordinary ATTACH, including when observed names
    /// prevent that optimization (DEC-2126.1), or when the dialect cannot
    /// spell a CHECK over the key columns' types that implies the bound
    /// (DEC-2346.1). `key` is the parent's key columns with their types, in
    /// key order, and `types` the schema's declared types. The choice travels
    /// in the plan, so apply and resume never choose another statement
    /// sequence.
    fn attach_scan_key(
        &self,
        _uid: &pbps_model::Uid,
        key: &[(pbps_model::ColumnName, pbps_model::ColumnType)],
        _types: &BTreeMap<pbps_model::TypeRef, pbps_model::ManagedType>,
    ) -> Vec<pbps_model::ColumnName> {
        key.iter().map(|(column, _)| column.clone()).collect()
    }

    /// Checks what a partition declares of its own against its parent's
    /// columns, which it has and does not declare (#1577): an index or a check
    /// on a partition names the parent's columns. [`validate_table`] sees the
    /// partition alone and so cannot. A dialect without partitions has none to
    /// check.
    ///
    /// [`validate_table`]: Dialect::validate_table
    fn validate_partition(
        &self,
        name: &TableName,
        partition: &Table,
        parent: &Table,
    ) -> Vec<DialectError>;

    /// A partition's own declarations may depend on rejected parent sources.
    fn validate_partition_with_sources(
        &self,
        name: &TableName,
        partition: &Table,
        parent: &Table,
        _parent_sources: pbps_model::diagnostic::ColumnSources<'_>,
    ) -> Vec<DialectError> {
        self.validate_partition(name, partition, parent)
    }

    /// The range partitions that extend a partitioned parent's declared
    /// series, from where its last one ends to `request.until` (#1789,
    /// DEC-1789.1). Pure: it reads the declarations in the request and
    /// nothing else, and the clock least of all.
    ///
    /// Refuses by default. A dialect without RANGE partitions has no series,
    /// and an empty answer would read as "nothing to add" about a table that
    /// can never take one.
    fn range_series(&self, _request: &RangeSeriesRequest<'_>) -> Result<RangeSeries, DialectError> {
        Err(DialectError::Unsupported {
            dialect: self.name(),
            feature: "generating a series of range partitions".to_owned(),
        })
    }

    /// Report-only emission metadata. Preview artifacts remain explainable
    /// without admission granting permission to emit or execute their SQL.
    fn statement_count(
        &self,
        _change: &Change,
        _strategy: Strategy,
        _mode: pbps_model::PlanMode,
    ) -> Result<usize, DialectError> {
        Err(DialectError::NotBuilt {
            dialect: self.name(),
            part: "statement-count observations".into(),
        })
    }

    /// The count of the change at `position`, for an engine whose statements
    /// for a change depend on the changes around it. By default they do not.
    fn statement_count_in(
        &self,
        changes: &[pbps_model::PlannedChange],
        position: usize,
        mode: pbps_model::PlanMode,
    ) -> Result<usize, DialectError> {
        let planned = &changes[position];
        self.statement_count(&planned.change, planned.strategy, mode)
    }

    /// [`Self::statement_count_in`] for every position of one plan. A loop over
    /// a plan keeps this function, so that an engine reads what the plan as a
    /// whole says once, as [`PlanDialect::prepare_emission`] lets it for the
    /// statements.
    fn prepare_statement_count<'a>(
        &'a self,
        changes: &'a [pbps_model::PlannedChange],
        mode: pbps_model::PlanMode,
    ) -> Box<dyn Fn(usize) -> Result<usize, DialectError> + 'a> {
        Box::new(move |position| self.statement_count_in(changes, position, mode))
    }

    /// Planning-time metadata only. Concrete engines answer through a private
    /// probe at the old refusal point; no executable statement group escapes.
    fn intermediate_tables(
        &self,
        change: &Change,
        strategy: Strategy,
    ) -> Result<Vec<TableName>, DialectError>;

    /// Names held between the statements of a declared type's schema move.
    /// Engines without declared type DDL have no intermediate names.
    fn intermediate_types(
        &self,
        change: &Change,
        strategy: Strategy,
    ) -> Result<Vec<pbps_model::TypeRef>, DialectError>;

    /// Questions to ask the data before this **plan** runs (SPEC §7.5).
    ///
    /// The unit is the plan and not one change, and that is not a convenience.
    /// Probes run before the first statement, so every name in them must be the
    /// name the database still has — and a plan that renames a column and then
    /// tightens it to NOT NULL describes that column by its *new* name.
    /// Building each probe in isolation would query a column that does not
    /// exist yet, and the check the pre-flight most needed to make is the one
    /// it would skip. A new table's key probes can instead ask about its
    /// declared rows, including a typed empty relation where it has none.
    ///
    /// "None" is the honest answer for a dialect that has
    /// not implemented them. A deliberately unbuilt check belongs in
    /// `unchecked`, with its object and reason; only executable queries belong
    /// in `probes`.
    fn preflight(&self, names: &pbps_model::plan_names::PlanNames<'_>) -> Preflight;

    /// Whether positional partition/column meetings have an engine proof producer.
    /// High-level representation guards remain independent of this capability.
    fn partition_meetings(&self) -> bool;

    /// Preflight with the checked baseline, for positional stored-row selection.
    fn preflight_with_sources(
        &self,
        names: &pbps_model::plan_names::PlanNames<'_>,
        partitions: &Partitions,
        _before: pbps_model::operation::Snapshot<'_>,
    ) -> Preflight {
        self.preflight_with(names, partitions)
    }

    /// [`Dialect::preflight`], told which table is whose partition.
    ///
    /// A change to a partitioned parent's column reaches every partition's
    /// stored rows, while a partition's own check or index names the
    /// partition, so a probe over the partition needs the parent's renames,
    /// retypes and added columns as its own (DEC-1699.1). The relation is not
    /// in the plan; the caller derives it from the database read the plan's
    /// baseline was checked against. `preflight` is this with no partitions.
    fn preflight_with(
        &self,
        names: &pbps_model::plan_names::PlanNames<'_>,
        _partitions: &Partitions,
    ) -> Preflight {
        self.preflight(names)
    }

    /// The probes with what apply has read from the engine. Missing facts
    /// grant nothing; they are not plan data.
    fn preflight_with_facts(
        &self,
        names: &pbps_model::plan_names::PlanNames<'_>,
        partitions: &Partitions,
        before: Option<pbps_model::operation::Snapshot<'_>>,
        _facts: &ApplyFacts,
    ) -> Preflight {
        match before {
            Some(before) => self.preflight_with_sources(names, partitions, before),
            None => self.preflight_with(names, partitions),
        }
    }

    /// The line that separates batches in a script for this dialect, if the
    /// dialect has batches at all.
    ///
    /// `GO` for SQL Server; `None` for PostgreSQL, where a script is just a
    /// sequence of statements. Used when rendering a plan into a script a human
    /// can read or paste into their own tooling.
    fn batch_separator(&self) -> Option<&'static str>;

    /// The statements that open, commit and roll back one transaction in this
    /// dialect.
    ///
    /// Required, not defaulted: a default here would be one engine's answer
    /// under a neutral name, the shape ADR-0011 found three times. SQL
    /// Server's `begin` has to carry `SET XACT_ABORT ON` or a failed statement
    /// leaves the earlier ones committable, and its `rollback` has to tolerate
    /// a transaction the server already killed; PostgreSQL needs neither.
    /// `pbps-db` runs these and owns the framing around them, and holds no SQL
    /// of its own (ADR-0014 §2).
    ///
    /// `zone` is the target's session time zone ([`SessionZone`]): the one the
    /// plan recorded at apply, the one the connection reported at `plan --db`.
    /// A parameter and not a field of the dialect, because the dialect is
    /// chosen before any connection exists, and a zone set on it afterwards is
    /// one call site away from being forgotten; here the compiler asks every
    /// caller (DEC-1916.1). An engine with no session zone ignores it.
    fn transaction_framing(&self, zone: &SessionZone) -> TransactionFraming;

    /// The statements that open, commit and roll back a read-only planning
    /// transaction in this dialect.
    ///
    /// Defaults to [`Dialect::transaction_framing`] so server engines keep
    /// their exact session pins and isolation level unchanged. SQLite overrides
    /// this with `BEGIN` (`pbps_sqlite::READ`) rather than `BEGIN IMMEDIATE`,
    /// holding a consistent read snapshot without taking the write lock.
    fn read_transaction_framing(&self, zone: &SessionZone) -> TransactionFraming {
        self.transaction_framing(zone)
    }

    /// The settings a deployment must run under, for a mode that opens no
    /// transaction to carry them.
    ///
    /// A dialect whose [`Dialect::transaction_framing`] `begin` carries session
    /// settings — because what a declared expression *means* depends on them —
    /// has a hole where a **staged** apply runs: that mode commits each
    /// statement on its own and never opens a transaction, so `begin` is never
    /// sent and the pins never happen. `--resume` makes it worse, because it
    /// starts on a fresh connection partway through the plan.
    ///
    /// So this is the same pins without the `BEGIN`, established on the
    /// connection before the first statement of a staged run. Rendered scripts
    /// carry the same list before their DDL; the client must send it before
    /// parsing later statements (DECISIONS 458). `None` is the
    /// right answer for a dialect whose framing carries nothing but the
    /// transaction — SQL Server's `SET XACT_ABORT ON` governs a transaction and
    /// means nothing outside one.
    ///
    /// `zone` as in [`Dialect::transaction_framing`].
    fn session_pins(&self, zone: &SessionZone) -> Option<String>;

    /// The transaction each pre-flight probe runs in, or `None` where a probe
    /// can run without one.
    ///
    /// A probe evaluates the operator's declared expression against the live
    /// rows, between "this plan was approved" and "these statements
    /// executed". On an engine where an expression can write — PostgreSQL
    /// accepts `CHECK (nextval('s') > 0)` — that evaluation is a side effect
    /// nobody approved, and one a rollback does not undo. A read-only
    /// transaction makes the engine refuse the write itself, so the probe fails
    /// and is reported unchecked, instead of pbps judging which expressions
    /// are safe to run (DECISIONS 537).
    ///
    /// The runner opens it with `begin` and always closes it with `rollback`,
    /// one transaction per probe, so a probe the engine refuses cannot abort
    /// the next one. It runs outside any transaction of the deployment's own.
    ///
    /// Required, not defaulted, for the reason [`Dialect::transaction_framing`]
    /// gives: whether an engine's expressions can write is the engine's
    /// answer, and a default would be one engine's answer under a neutral name.
    fn probe_framing(&self) -> Option<TransactionFraming>;

    /// Whether a read-back can tell a cell of this column that is at its
    /// default from one that is not.
    ///
    /// The row reader asks the engine to confirm a cell at its default only
    /// where the default is a literal and the type has `=`; anything else is
    /// read as a value nobody can tell from the default. A caller holding a
    /// row to "at its default" has to ask the same question, or it refuses a
    /// `NEWID()` cell for being there (DECISIONS 191). `false` is the answer of
    /// a dialect that cannot confirm anything.
    fn reads_back_at_default(&self, column: &pbps_model::Column) -> bool;

    /// What this dialect could **not** answer about the declarations offline.
    ///
    /// Not errors and not warnings about the declarations: notes about the
    /// check itself. `validate` runs with no connection (SPEC §9.1 makes it a
    /// preview), and some questions have no offline answer at all — whether
    /// two declared row keys are one row is decided by the live key column's
    /// collation, which ADR-0013 §5 keeps out of `pbps-model` on purpose. A
    /// command that reports clean about a question it never asked is the
    /// silence this project's own rule is about: absent, empty and unreadable
    /// are three different answers.
    ///
    /// Empty is the right answer for a dialect whose offline
    /// checks are complete (DECISIONS 327).
    fn declaration_notes(&self, schema: &Schema) -> Vec<String>;

    /// The column base types this engine has deprecated, each with the advice
    /// a `column.no-deprecated-type` finding gives, in the type's canonical
    /// spelling ([`normalize_type`](Dialect::normalize_type)).
    ///
    /// The dialect answers because the policy crate holds no dialect
    /// knowledge (DECISIONS 187), and what one engine deprecated is ordinary
    /// on another: `text` is SQL Server's deprecated LOB type and PostgreSQL's
    /// everyday string (DEC-1869.1). Empty for the stand-ins in
    /// tests; each real dialect states its own list.
    fn deprecated_types(&self) -> &'static [(&'static str, &'static str)];
}

/// The name a module holds in the namespace its schema's tables are in, where the
/// engine keeps the two together (`Dialect::shares_namespace_with_tables`), and
/// `None` where it does not. The one place that says so, for the check below and for
/// a command that must not hand a table a name such a module holds (`rename-table`).
pub fn name_shared_with_tables(
    dialect: &(impl Dialect + ?Sized),
    id: &ModuleId,
    module: &Module,
) -> Option<ObjectName> {
    dialect
        .shares_namespace_with_tables(module.kind)
        .then(|| id.object_name())
}

/// Every refusal `validate` makes because two things hold one name in the namespace
/// tables share with other relations: a module and a table, a history table and what
/// holds its name, an index, a key, a sequence (declared or a serial column's own) or an
/// engine-generated name and a table, a constraint and a table where the engine
/// keeps them together, and a partition's own trigger and one its parent clones onto it. The one place that lists these passes, so `validate` and a
/// command that must not hand a table a name `validate` would refuse (`rename-table`)
/// ask the same questions, and a new pass is added here or is in neither.
pub fn name_collisions(
    schema: &Schema,
    dialect: &(impl Dialect + ?Sized),
    conflicts: &pbps_model::diagnostic::SourceConflicts,
) -> Vec<String> {
    name_problems(schema, dialect, conflicts).0
}

/// [`name_collisions`] and, beside it, the routine shapes the same module pass found
/// (a routine declared with or without the argument list its engine does not take),
/// which need no second holder: what `validate` asks, from one pass over the modules.
pub fn name_problems(
    schema: &Schema,
    dialect: &(impl Dialect + ?Sized),
    conflicts: &pbps_model::diagnostic::SourceConflicts,
) -> (Vec<String>, Vec<String>) {
    let (mut problems, shapes) = module_name_problems(schema, dialect);
    problems.extend(check_history_names(schema, dialect));
    problems.extend(check_index_names_with_sources(schema, dialect, conflicts));
    problems.extend(check_constraint_names(schema, dialect));
    // And a partition's own trigger, check or foreign key named as a trigger its parent
    // clones onto it (#1632): two holders of one name like the rest, so a rename that
    // would write such declarations is refused with them.
    problems.extend(check_partition_triggers(schema, dialect));
    (problems, shapes)
}

/// Renders emitted statements as one script, honouring [`Statement::own_batch`].
///
/// This lives here rather than in the CLI because "what a runnable script looks
/// like" is dialect knowledge — but only the separator differs per dialect, so
/// the walk itself is shared.
/// The whole-schema module rules that only the engine can answer.
///
/// The dialect-free half lives in `pbps_model::module::check_names`. These two
/// are here because their answer differs by engine (ADR-0009 §1,
/// DECISIONS 201):
///
/// - a module competing for its name with a table, or with another module,
///   which is a rule about one namespace and holds for views everywhere and
///   for routines only on SQL Server;
/// - a declared signature on an engine where that kind does not overload,
///   which names an object that engine cannot have.
///
/// Both would otherwise surface as an engine error at apply time, on a
/// database that is already half-changed.
///
/// The module-against-module half exists because this crate's callers stopped
/// getting it for free (DECISIONS 204). `Schema::modules` was keyed by
/// `ObjectName`, so two
/// modules with one name could not both be in the map; keyed by `ModuleId`
/// they can — a trigger is distinguished by its table and a routine by its
/// signature — and on an engine that keeps them in one namespace per schema
/// that is a pair of objects it cannot have. Removing the reason for a
/// guarantee is not the same as replacing it.
pub fn check_module_names(schema: &Schema, dialect: &(impl Dialect + ?Sized)) -> Vec<String> {
    let (mut problems, shapes) = module_name_problems(schema, dialect);
    problems.extend(shapes);
    problems
}

/// The collisions, and the routine shapes, of the declared modules.
fn module_name_problems(
    schema: &Schema,
    dialect: &(impl Dialect + ?Sized),
) -> (Vec<String>, Vec<String>) {
    let mut problems = Vec::new();
    let mut shapes = Vec::new();
    if dialect.trigger_names_are_database_wide() {
        let mut seen: BTreeMap<Cow<'_, str>, &ModuleId> = BTreeMap::new();
        for id in schema
            .modules
            .iter()
            .filter(|(_, module)| module.kind == ModuleKind::Trigger)
            .map(|(id, _)| id)
        {
            if let Some(first) = seen.insert(dialect.fold_ident(id.name()), id) {
                problems.push(format!(
                    "`{first}` and `{id}` are both triggers named `{name}`; {} keeps one \
                     namespace for all trigger names, so it can hold only one of them, whichever \
                     tables they are on",
                    dialect.name(),
                    name = pbps_model::escape::Escaped(id.name()),
                    id = id.shown(),
                    first = first.shown()
                ));
            }
        }
    }
    // Only the kinds the engine keeps beside tables: the rest have namespaces
    // of their own, where `ModuleId` is already the whole identity.
    let mut shared: BTreeMap<ObjectName, &ModuleId> = BTreeMap::new();
    for (id, module) in &schema.modules {
        if let Some(name) = name_shared_with_tables(dialect, id, module) {
            if let Some(first) = shared.insert(name.clone(), id)
                && first != id
            {
                problems.push(format!(
                    "`{first}` and `{id}` are both declared as `{name}`; {} keeps them in one \
                     namespace per schema, so it can hold only one of them",
                    dialect.name(),
                    name = name.shown(),
                    id = id.shown(),
                    first = first.shown()
                ));
            }
            if schema.tables.contains_key(&name) {
                problems.push(format!(
                    "`{name}` is declared both as a table and as a {}; {} keeps tables and {}s \
                     in one namespace per schema",
                    module.kind,
                    dialect.name(),
                    module.kind,
                    name = name.shown()
                ));
            }
        }
        match id {
            ModuleId::Routine(_) if !dialect.overloads(module.kind) => {
                shapes.push(format!(
                    "`{id}` is declared with an argument list, but {} does not overload a {}: \
                     name it `{}` instead",
                    dialect.name(),
                    module.kind,
                    id.object_name().shown(),
                    id = id.shown()
                ));
            }
            // The mirror image. Where the kind overloads, the engine identifies
            // every routine by its argument types — the one taking none as
            // `app.f()` — so a bare name is a key the engine never reads back
            // under, and connected planning would see the same routine as a
            // drop and a create.
            ModuleId::Named(_) if dialect.overloads(module.kind) => {
                shapes.push(format!(
                    "`{id}` is declared without an argument list, but {} identifies a {} by its \
                     argument types: name it `{id}()` if it takes none, or list the types",
                    dialect.name(),
                    module.kind,
                    id = id.shown()
                ));
            }
            ModuleId::Routine(_) | ModuleId::Named(_) | ModuleId::Trigger { .. } => {}
        }
    }
    (problems, shapes)
}

/// The most columns a partition key may have on a standard build.
const PARTITION_MAX_KEYS: usize = 32;

/// What only the whole schema can say about partitions (#1170, #1632): a
/// partition's parent is a declared partitioned table, and not itself a
/// partition (nested partitioning is not held); its bound is of its parent's
/// strategy, a range with one datum per key column at each end; and a parent
/// has one default partition at most. Measured on 16 and 18, the engine
/// refuses, mid-apply, a key of more than 32 columns, a LIST key of more
/// than one column, a DEFAULT under HASH, a LIST value two partitions both
/// take, and hash partitions that overlap or whose moduli do not each divide
/// the next larger one; each is named here instead (DEC-1632.1).
pub fn check_partitions(schema: &Schema) -> Vec<String> {
    let mut problems = Vec::new();
    let mut defaults: BTreeMap<&TableName, &TableName> = BTreeMap::new();
    let mut listed: BTreeMap<(&TableName, &pbps_model::ListDatum), &TableName> = BTreeMap::new();
    let mut hashed: BTreeMap<&TableName, Vec<(u32, u32, &TableName)>> = BTreeMap::new();
    for (name, table) in &schema.tables {
        if let Some(by) = &table.partition_by
            && by.strategy == pbps_model::PartitionStrategy::List
            && by.columns.len() != 1
        {
            problems.push(format!(
                "`{name}` is partitioned by LIST over {} columns, and a LIST key is one column",
                by.columns.len(),
                name = name.shown()
            ));
        }
        // The engine's PARTITION_MAX_KEYS, fixed when it is built: measured
        // on 16 and 18, a RANGE or HASH key of 32 columns is taken and one of
        // 33 refused ("cannot partition using more than 32 columns").
        if let Some(by) = &table.partition_by
            && by.columns.len() > PARTITION_MAX_KEYS
        {
            problems.push(format!(
                "`{name}` is partitioned over {} columns, and PostgreSQL partitions over at \
                 most {PARTITION_MAX_KEYS}",
                by.columns.len(),
                name = name.shown()
            ));
        }
    }
    for (child, table) in &schema.tables {
        let Some(of) = &table.partition_of else {
            continue;
        };
        let Some(parent) = schema.tables.get(&of.parent) else {
            problems.push(format!(
                "`{child}` is a partition of `{}`, which is not declared",
                of.parent.shown(),
                child = child.shown()
            ));
            continue;
        };
        let Some(by) = &parent.partition_by else {
            problems.push(format!(
                "`{child}` is a partition of `{}`, which declares no `partition_by`",
                of.parent.shown(),
                child = child.shown()
            ));
            continue;
        };
        if parent.partition_of.is_some() {
            problems.push(format!(
                "`{}` is both partitioned and a partition, and pbps does not hold nested \
                 partitioning",
                of.parent.shown()
            ));
        }
        if let Some(strategy) = of.bound.strategy()
            && strategy != by.strategy
        {
            problems.push(format!(
                "`{child}` is bounded as a {} partition, and `{}` is partitioned by {}",
                strategy.keyword(),
                of.parent.shown(),
                by.strategy.keyword(),
                child = child.shown()
            ));
            continue;
        }
        match &of.bound {
            pbps_model::PartitionBound::Default
                if by.strategy == pbps_model::PartitionStrategy::Hash =>
            {
                problems.push(format!(
                    "`{child}` is the default partition of `{}`, which is partitioned by HASH \
                     and takes none",
                    of.parent.shown(),
                    child = child.shown()
                ));
            }
            pbps_model::PartitionBound::Default => {
                if let Some(first) = defaults.insert(&of.parent, child) {
                    problems.push(format!(
                        "`{first}` and `{child}` are both the default partition of `{}`, which \
                         takes one",
                        of.parent.shown(),
                        first = first.shown(),
                        child = child.shown()
                    ));
                }
            }
            pbps_model::PartitionBound::Range { from, to } => {
                let key = by.columns.len();
                if from.len() != key || to.len() != key {
                    problems.push(format!(
                        "`{child}` is bounded by {} value(s) from and {} to, and `{}` is \
                         partitioned by {key} column(s): give one value per key column at each \
                         end",
                        from.len(),
                        to.len(),
                        of.parent.shown(),
                        child = child.shown()
                    ));
                }
            }
            pbps_model::PartitionBound::List { values } => {
                if values.is_empty() {
                    problems.push(format!(
                        "`{child}` is a LIST partition of no values",
                        child = child.shown()
                    ));
                }
                for value in values {
                    if let Some(first) = listed.insert((&of.parent, value), child)
                        && first != child
                    {
                        let value = match value {
                            pbps_model::ListDatum::Null => "NULL".to_owned(),
                            pbps_model::ListDatum::Value(v) => format!("'{v}'"),
                        };
                        problems.push(format!(
                            "`{first}` and `{child}` both take {value} of `{}`, which routes a \
                             value to one partition",
                            of.parent.shown(),
                            first = first.shown(),
                            child = child.shown()
                        ));
                    }
                }
            }
            pbps_model::PartitionBound::Hash { modulus, remainder } => {
                if *modulus == 0 || remainder >= modulus {
                    problems.push(format!(
                        "`{child}` takes remainder {remainder} of modulus {modulus}: a modulus \
                         is at least 1, and a remainder below it",
                        child = child.shown()
                    ));
                    continue;
                }
                // The grammar reads both as a signed int: measured on 16 and
                // 18, a modulus of 2147483647 is taken and 2147483648 is a
                // syntax error. A remainder is below its modulus, so the
                // modulus is the one to bound.
                if i32::try_from(*modulus).is_err() {
                    problems.push(format!(
                        "`{child}` takes modulus {modulus}, and PostgreSQL takes a modulus up \
                         to {}",
                        i32::MAX,
                        child = child.shown()
                    ));
                    continue;
                }
                hashed
                    .entry(&of.parent)
                    .or_default()
                    .push((*modulus, *remainder, child));
            }
        }
    }
    // Hash partitions: each modulus a factor of the next larger, and no two
    // taking a row both would. With the smaller modulus a factor of the
    // larger, a row with remainder r of the larger has r mod the smaller of
    // the smaller.
    for (parent, partitions) in &hashed {
        let mut moduli: Vec<u32> = partitions.iter().map(|p| p.0).collect();
        moduli.sort_unstable();
        moduli.dedup();
        if let Some(pair) = moduli.windows(2).find(|w| w[1] % w[0] != 0) {
            problems.push(format!(
                "`{parent}`'s hash partitions have moduli {} and {}: each modulus must be a \
                 factor of the next larger one",
                pair[0],
                pair[1],
                parent = parent.shown()
            ));
            continue;
        }
        for (i, (m1, r1, a)) in partitions.iter().enumerate() {
            for (m2, r2, b) in &partitions[i + 1..] {
                let (small, large) = if m1 <= m2 {
                    ((m1, r1), (m2, r2))
                } else {
                    ((m2, r2), (m1, r1))
                };
                if large.1 % small.0 == *small.1 {
                    problems.push(format!(
                        "`{a}` and `{b}` both take rows of `{parent}`: remainder {} of modulus \
                         {} lies within remainder {} of modulus {}",
                        large.1,
                        large.0,
                        small.1,
                        small.0,
                        a = a.shown(),
                        b = b.shown(),
                        parent = parent.shown()
                    ));
                }
            }
        }
    }
    problems
}

/// Whether a system-versioned table's history (#1176) takes a name something
/// else in the declaration holds: another table's history, or any object the
/// engine keeps beside tables. That is a table, a module of a kind that shares
/// the namespace, and, where constraints share it too, a named constraint.
/// The history is a table in the database, in the schema's one namespace,
/// though no declaration lists it as one, so its creation would meet the other
/// object mid-apply.
///
/// Not a generated default's names (#1501 review): of the two
/// [`Dialect::generated_constraint_names`] gives, `CREATE TABLE` takes the
/// first and only a later rename the fallback, so reserving both refuses a
/// valid plan. A default already parked at either is the connected walk's.
pub fn check_history_names(schema: &Schema, dialect: &(impl Dialect + ?Sized)) -> Vec<String> {
    // Every name the declaration puts in that namespace, with what holds it.
    let mut held: BTreeMap<TableName, String> = BTreeMap::new();
    for name in schema.tables.keys() {
        held.insert(name.clone(), "a table".to_owned());
    }
    for (id, module) in &schema.modules {
        if dialect.shares_namespace_with_tables(module.kind) {
            held.insert(id.object_name(), format!("a {}", module.kind));
        }
    }
    if dialect.constraints_share_namespace_with_tables() {
        for (table_name, table) in &schema.tables {
            let named = table
                .primary_key
                .iter()
                .filter_map(|pk| pk.name.clone())
                .chain(table.unique.keys().cloned())
                .chain(table.foreign_keys.keys().cloned())
                .chain(table.checks.keys().cloned());
            for name in named {
                held.insert(
                    TableName::new(table_name.schema.clone(), name.into_raw()),
                    format!(
                        "a constraint of `{table_name}`",
                        table_name = table_name.shown()
                    ),
                );
            }
        }
    }
    let mut problems = Vec::new();
    let mut histories: BTreeMap<&TableName, &TableName> = BTreeMap::new();
    for (table, versioning) in schema.tables.iter().filter_map(|(name, t)| {
        t.system_time
            .as_ref()
            .and_then(|st| st.versioning.as_ref())
            .map(|v| (name, v))
    }) {
        let history = &versioning.history;
        if let Some(what) = held.get(history) {
            problems.push(format!(
                "`{table}` names `{history}` as its history table, which is also declared as \
                 {what}; {} keeps them in one namespace per schema, and the history is created \
                 with `{table}`, so name it something else",
                dialect.name(),
                table = table.shown(),
                history = history.shown()
            ));
        }
        if let Some(first) = histories.insert(history, table) {
            problems.push(format!(
                "`{first}` and `{table}` both name `{history}` as their history table; each \
                 system-versioned table needs its own",
                first = first.shown(),
                table = table.shown(),
                history = history.shown()
            ));
        }
    }
    problems
}

/// A foreign key whose referenced table is another table's declared history
/// (#1513). A history has no key to reference: SQL Server refuses a primary
/// key, a UNIQUE constraint or a unique index on one (13558, 13583, 13741),
/// and refuses the foreign key itself (13565, measured on 17.0). The referenced
/// table is declared nowhere, which a foreign key may otherwise do, so without
/// this the engine refuses `ADD FOREIGN KEY` mid-apply.
///
/// Offline, a name is the history only as written: the collation that says
/// which spellings are one is the server's, not the file's (DEC-1243.1). The
/// connected plan asks it, through [`history_references_under`] (#1625).
pub fn check_history_references(schema: &Schema, dialect: &(impl Dialect + ?Sized)) -> Vec<String> {
    history_references_under(schema, dialect, |a, b| a == b)
}

/// [`check_history_references`], with `same` saying which two names the
/// database reads as one (#1625): on a case-insensitive SQL Server database
/// a key to `dbo.t_history` references the history declared as
/// `dbo.T_History`, and the engine refuses it as it would the exact spelling.
pub fn history_references_under(
    schema: &Schema,
    dialect: &(impl Dialect + ?Sized),
    same: impl Fn(&TableName, &TableName) -> bool,
) -> Vec<String> {
    let histories: Vec<(&TableName, &TableName)> = schema
        .tables
        .iter()
        .filter_map(|(name, t)| {
            t.system_time
                .as_ref()
                .and_then(|st| st.versioning.as_ref())
                .map(|v| (&v.history, name))
        })
        .collect();
    let mut problems = Vec::new();
    for (table_name, table) in &schema.tables {
        for (fk_name, fk) in &table.foreign_keys {
            let referenced = &fk.references_table;
            let Some((history, versioned)) = histories
                .iter()
                .find(|(history, _)| same(referenced, history))
            else {
                continue;
            };
            // A spelling only the collation joins says which history it is.
            let declared = if referenced == *history {
                String::new()
            } else {
                format!(
                    " (declared as `{history}`, one name under the database's collation)",
                    history = history.shown()
                )
            };
            problems.push(format!(
                "foreign key `{fk_name}` on `{table_name}` references `{referenced}`, the \
                 history table of `{versioned}`{declared}; a history table has no key a \
                 foreign key can reference, and {} refuses one there",
                dialect.name(),
                table_name = table_name.shown(),
                referenced = referenced.shown(),
                versioned = versioned.shown(),
                fk_name = fk_name.shown(),
            ));
        }
    }
    problems
}

/// An `INSTEAD OF` trigger declared on a system-versioned table (#1176):
/// SQL Server refuses one there (13569), and takes an `AFTER` trigger, or
/// either kind on a table with a period alone (measured on 17.0). The
/// trigger's timing is the first of `FOR`, `AFTER` or `INSTEAD` in its code,
/// which is where a definition starts after any `WITH` options.
pub fn check_system_time_triggers(
    schema: &Schema,
    dialect: &(impl Dialect + ?Sized),
) -> Vec<String> {
    let mut problems = Vec::new();
    for (id, module) in &schema.modules {
        let ModuleId::Trigger { on, name } = id else {
            continue;
        };
        let versioned = schema
            .tables
            .get(on)
            .and_then(|t| t.system_time.as_ref())
            .is_some_and(|st| st.versioning.is_some());
        if !versioned {
            continue;
        }
        let code = dialect.code_only(&module.definition).to_ascii_uppercase();
        let timing = code
            .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .find(|word| matches!(*word, "FOR" | "AFTER" | "INSTEAD"));
        if timing == Some("INSTEAD") {
            problems.push(format!(
                "trigger `{name}` on `{on}` is INSTEAD OF, which {} refuses on a \
                 system-versioned table; make it AFTER, or leave `versioning` out",
                dialect.name(),
                on = on.shown()
            ));
        }
    }
    problems
}

/// A partition's own trigger, check or foreign key named as a trigger its
/// parent clones onto it (#1632). Measured on 16 and 18, a parent's row
/// trigger is cloned onto every partition under its name, so a trigger of the
/// partition's own under that name fails as `already exists`, whatever it
/// does; a statement trigger is not cloned, and its name is free. A
/// constraint trigger's clone has a `pg_constraint` row under that name too,
/// where an own check or foreign key under it fails the same way.
pub fn check_partition_triggers(schema: &Schema, dialect: &(impl Dialect + ?Sized)) -> Vec<String> {
    let mut problems = Vec::new();
    for (name, table) in &schema.tables {
        let Some(of) = &table.partition_of else {
            continue;
        };
        for (id, module) in &schema.modules {
            let ModuleId::Trigger { on, name: trigger } = id else {
                continue;
            };
            if on != &of.parent || !dialect.clones_to_partitions(module) {
                continue;
            }
            let own_trigger = ModuleId::Trigger {
                on: name.clone(),
                name: trigger.clone(),
            };
            if schema.modules.contains_key(&own_trigger) {
                problems.push(format!(
                    "trigger `{trigger}` on `{name}` is named as its parent's row trigger \
                     `{id}`, which {} clones onto every partition under that name; name it \
                     otherwise",
                    dialect.name(),
                    name = name.shown(),
                    id = id.shown()
                ));
            }
            if dialect.declares_a_constraint(module) {
                for (kind, held) in [
                    ("check", table.checks.contains_key(trigger.as_str())),
                    (
                        "foreign key",
                        table.foreign_keys.contains_key(trigger.as_str()),
                    ),
                ] {
                    if held {
                        problems.push(format!(
                            "{kind} `{trigger}` on `{name}` is named as its parent's \
                             constraint trigger `{id}`, whose clone on every partition is a \
                             constraint under that name on {}; name it otherwise",
                            dialect.name(),
                            name = name.shown(),
                            id = id.shown()
                        ));
                    }
                }
            }
        }
    }
    problems
}

/// `schema`, a read-back, with every `serial`'s sequence named (#1631).
///
/// A read leaves the name out where the engine generated it under the table
/// and column it reads, so there it is known. A declaration that leaves it
/// out does not know it: a rename keeps the sequence's name, so a git
/// baseline's unnamed sequence may be one an earlier table generated. The
/// differ compares a name only where both sides give one, so a base that is
/// a read is named in full first, and one that is a declaration is not.
pub fn name_read_sequences(schema: &mut Schema, dialect: &(impl Dialect + ?Sized)) {
    for (name, table) in &mut schema.tables {
        for (column, spec) in &mut table.columns {
            if let pbps_model::ValueSource::Sequence(sequence) = &mut spec.value_source
                && sequence.name.is_none()
            {
                sequence.name = dialect.owned_sequence_name(name, column.raw(), sequence);
            }
        }
    }
}

/// The whole-schema question of whether a declared index, or the index behind
/// a named primary key or unique constraint, collides with another relation
/// in its schema — a third case of the namespace-sharing rule 201 moved to
/// the dialect, not a new one (issue #176, DECISIONS 453).
///
/// `false` from [`Dialect::indexes_share_namespace_with_tables`] means this
/// engine has no such namespace to collide in, so there is nothing to check —
/// the same short-circuit `check_module_names` takes per module kind.
///
/// The namespace is seeded with every table and every module kind that shares
/// it too (a view, on PostgreSQL) — the same boundary
/// [`Dialect::shares_namespace_with_tables`] already draws — and then every
/// table's declared index, primary-key and unique-constraint names are folded
/// in, each checked against everything already claimed. A check or
/// foreign-key constraint has no backing index and is not in this union
/// (ADR-0009 §1; issue #179 owns per-table constraint-kind reuse). An exclusion
/// constraint is backed by an index of its name, so it is in it.
/// Declared owned-sequence names are fixed claims too (DEC-1898.1), checked
/// against those names and one another. Engine-generated relations may yield
/// to them, so these fixed names do not themselves collide with a generated
/// first choice or fallback. An unnamed owned sequence claims nothing here:
/// a rename may have kept an earlier name, which only a connected plan knows.
///
/// # The one pair this does not report, and who owns it instead
///
/// A named primary key and a unique constraint **on the same table** sharing a
/// name is already refused by [`Table::constraint_name_conflicts`], which every
/// dialect's `validate_table` runs. Reporting it here too earned one
/// declaration two findings for one defect — on `validate`, and again on the
/// connected planning and bootstrap gates that run the same list
/// (DECISIONS 141, 507; issue #498).
///
/// The table-local rule owns it, because it is the narrower and the
/// engine-independent one: two constraints of one table may not share a name on
/// either engine, while this function does not run at all where indexes have no
/// shared namespace. Nothing else moves. An index against a key constraint, a
/// key constraint against a table or a view, and two key constraints on
/// *different* tables are each still reported here — the last because no
/// table-local rule can see across tables — and a check or foreign key sharing
/// a name is still the table-local rule's alone.
pub fn check_index_names(schema: &Schema, dialect: &(impl Dialect + ?Sized)) -> Vec<String> {
    check_index_names_with_sources(schema, dialect, &Default::default())
}

/// Only the fixed owned-sequence-name refusals from [`check_index_names`].
/// Offline planning uses this narrower gate without adopting the other
/// relation-name refusals that belong to validation and connected planning.
/// Both paths share the claim rule and its diagnostic text (DEC-1898.1).
pub fn check_fixed_sequence_names(
    schema: &Schema,
    dialect: &(impl Dialect + ?Sized),
) -> Vec<String> {
    if !dialect.indexes_share_namespace_with_tables() {
        return Vec::new();
    }
    let (mut claimed, _) = declared_relation_claims(schema, dialect);
    let (_, problems) =
        claim_fixed_sequence_names(schema, dialect, &Default::default(), &mut claimed);
    problems
}

/// A name already taken, and by what. `key_of` is the table whose own
/// constraint-name rule already covers this claim — `Some` for a named
/// primary key or unique constraint, `None` for an index, a table or a
/// module, which that rule does not compare.
struct RelationClaim<'a> {
    descriptor: String,
    key_of: Option<&'a TableName>,
}

fn declared_relation_claims<'a>(
    schema: &'a Schema,
    dialect: &(impl Dialect + ?Sized),
) -> (BTreeMap<ObjectName, RelationClaim<'a>>, Vec<String>) {
    let unclaimed = |descriptor| RelationClaim {
        descriptor,
        key_of: None,
    };
    let mut problems = Vec::new();
    let mut claimed: BTreeMap<ObjectName, RelationClaim<'_>> = BTreeMap::new();
    for name in schema.tables.keys() {
        claimed.insert(
            name.clone(),
            unclaimed(format!("table `{name}`", name = name.shown())),
        );
    }
    for (id, module) in &schema.modules {
        if dialect.shares_namespace_with_tables(module.kind) {
            claimed.insert(
                id.object_name(),
                unclaimed(format!("{} `{id}`", module.kind, id = id.shown())),
            );
        }
    }
    // A standalone sequence is a relation too (#2721). Claimed before the indexes and keys,
    // so those find it taken; and against the tables and views already claimed above, which
    // it would otherwise replace without a word.
    for name in schema.sequences.keys() {
        let descriptor = format!("sequence `{name}`", name = name.shown());
        if let Some(existing) = claimed.insert(name.clone(), unclaimed(descriptor.clone())) {
            problems.push(format!(
                "{} and {descriptor} are both named `{name}`; {} keeps tables, views, indexes \
                 and sequences in one namespace per schema, so it can hold only one of them",
                existing.descriptor,
                dialect.name(),
                name = name.shown()
            ));
        }
    }
    for (table_name, table) in &schema.tables {
        let mut declared: Vec<(&str, RelationClaim<'_>)> = Vec::new();
        for index_name in table.indexes.keys() {
            declared.push((
                index_name.raw(),
                unclaimed(format!(
                    "index `{table_name}.{index_name}`",
                    table_name = table_name.shown(),
                    index_name = index_name.shown(),
                )),
            ));
        }
        if let Some(pk_name) = table
            .primary_key
            .as_ref()
            .and_then(|pk| pk.name.as_ref().map(pbps_model::ObjectLocalName::raw))
        {
            declared.push((
                pk_name,
                RelationClaim {
                    descriptor: format!(
                        "primary key `{table_name}.{pk_name}`",
                        pk_name = pbps_model::escape::Escaped(pk_name),
                        table_name = table_name.shown()
                    ),
                    key_of: Some(table_name),
                },
            ));
        }
        for unique_name in table.unique.keys() {
            declared.push((
                unique_name.raw(),
                RelationClaim {
                    descriptor: format!(
                        "unique constraint `{table_name}.{unique_name}`",
                        table_name = table_name.shown(),
                        unique_name = unique_name.shown(),
                    ),
                    key_of: Some(table_name),
                },
            ));
        }
        // An exclusion constraint is built on an index of its own name, a relation of its
        // schema, so it collides with an index or a key of another table, as a key does
        // (42P07, measured on 18.6, #2448 PR E2). A partition is a table here, so its own
        // exclusions are claimed as a table's are. It is a constraint of its table too, so
        // against that table's own keys and exclusions the table-local rule speaks, once.
        for exclusion in table.exclude.keys() {
            declared.push((
                exclusion.raw(),
                RelationClaim {
                    descriptor: format!(
                        "exclusion constraint `{table_name}.{exclusion}`",
                        table_name = table_name.shown(),
                        exclusion = exclusion.shown(),
                    ),
                    key_of: Some(table_name),
                },
            ));
        }
        if !dialect.keys_claim_index_name() {
            declared.retain(|(_, claim)| claim.key_of.is_none());
        }
        for (name, claim) in declared {
            let claim_name = ObjectName::new(table_name.schema.clone(), name);
            let descriptor = claim.descriptor.clone();
            let key_of = claim.key_of;
            if let Some(existing) = claimed.insert(claim_name.clone(), claim) {
                // Both sides a named key constraint of the same table: the
                // table-local rule has already refused this declaration, and
                // saying so twice does not make it more refused.
                if existing.key_of.is_some() && existing.key_of == key_of {
                    continue;
                }
                problems.push(format!(
                    "{} and {descriptor} are both named `{claim_name}`; {} keeps tables, \
                     views and indexes in one namespace per schema, so it can hold only one of \
                     them",
                    existing.descriptor,
                    dialect.name(),
                    claim_name = claim_name.shown()
                ));
            }
        }
    }
    (claimed, problems)
}

fn claim_fixed_sequence_names(
    schema: &Schema,
    dialect: &(impl Dialect + ?Sized),
    conflicts: &pbps_model::diagnostic::SourceConflicts,
    claimed: &mut BTreeMap<ObjectName, RelationClaim<'_>>,
) -> (BTreeSet<ObjectName>, Vec<String>) {
    // Fixed sequence names are checked against declared relations and one
    // another, while generated relations may yield to them (DEC-1898.1).
    // An unnamed serial may keep a name from before a rename; only a
    // connected plan knows the name it actually creates or keeps (#1899).
    let mut problems = Vec::new();
    let mut fixed_names = BTreeSet::new();
    for (table_name, table) in &schema.tables {
        let sources = pbps_model::diagnostic::ColumnSources::new(conflicts.get(table_name));
        for (column, spec) in &table.columns {
            for source in sources.get(column.raw(), spec) {
                let pbps_model::ValueSource::Sequence(pbps_model::OwnedSequence {
                    name: Some(name),
                    ..
                }) = source
                else {
                    continue;
                };
                let claim_name = ObjectName::new(table_name.schema.clone(), name.clone());
                let descriptor = format!(
                    "the sequence of `serial` column `{table_name}.{column}`",
                    table_name = table_name.shown(),
                    column = column.shown(),
                );
                fixed_names.insert(claim_name.clone());
                if let Some(existing) = claimed.insert(
                    claim_name.clone(),
                    RelationClaim {
                        descriptor: descriptor.clone(),
                        key_of: None,
                    },
                ) {
                    problems.push(format!(
                        "{} and {descriptor} are both named `{claim_name}`; {} keeps tables, \
                           views, indexes and sequences in one namespace per schema, so it can \
                           hold only one of them. Rename the other object, or the sequence's \
                           `sequence: {{name: ...}}`.",
                        existing.descriptor,
                        dialect.name(),
                        claim_name = claim_name.shown(),
                    ));
                }
            }
        }
    }
    (fixed_names, problems)
}

/// The same namespace check for a diagnostic recovery schema, retaining its
/// supplied sources through both initial name claims and fallback simulation.
pub fn check_index_names_with_sources(
    schema: &Schema,
    dialect: &(impl Dialect + ?Sized),
    conflicts: &pbps_model::diagnostic::SourceConflicts,
) -> Vec<String> {
    if !dialect.indexes_share_namespace_with_tables() {
        return Vec::new();
    }
    let (mut claimed, mut problems) = declared_relation_claims(schema, dialect);
    // The names the engine generates for what a table implies: the index
    // behind an unnamed primary key, the sequence behind an identity column.
    // Asked after every declared name is in, because which of two claimants
    // the engine lets have a name depends on which is created first — a
    // generated name the engine finds taken gets a numeric suffix instead,
    // measured — and a plan's order is not one to depend on. So a generated
    // name that meets a declared one is refused whichever comes first; two
    // generated names that meet are not, because the engine resolves that
    // itself (#465, DEC-465.1). It resolves it by suffixing the later one,
    // so the names it may fall back to are in play as well (#987).
    let declared_names: BTreeSet<ObjectName> = claimed.keys().cloned().collect();
    let (fixed_names, fixed_problems) =
        claim_fixed_sequence_names(schema, dialect, conflicts, &mut claimed);
    problems.extend(fixed_problems);
    let mut claimants = Vec::new();
    for (table_name, table) in &schema.tables {
        let sources = pbps_model::diagnostic::ColumnSources::new(conflicts.get(table_name));
        for (i, relation) in dialect
            .implicit_relation_names_with_sources(table_name, table, sources)
            .into_iter()
            .enumerate()
        {
            let claim_name = ObjectName::new(table_name.schema.clone(), relation.name.clone());
            if declared_names.contains(&claim_name) {
                let existing = &claimed[&claim_name];
                problems.push(format!(
                    "{} and {} are both named `{claim_name}`; {} keeps tables, views, indexes \
                     and sequences in one namespace per schema, so it can hold only one of \
                     them, and which one depends on the order they are created in. {}",
                    existing.descriptor,
                    relation.descriptor,
                    dialect.name(),
                    relation.remedy,
                    claim_name = claim_name.shown()
                ));
            }
            claimants.push(Claimant {
                table_name,
                table,
                sources,
                i,
                relation,
                first: claim_name,
            });
        }
    }
    // The constraint names already in each schema, which a claimant that
    // yields to constraints finds taken before any other claimant is created.
    let constraint_names: BTreeSet<ObjectName> = schema
        .tables
        .iter()
        .flat_map(|(table_name, table)| {
            table
                .primary_key
                .iter()
                .filter_map(|pk| pk.name.as_ref().map(pbps_model::ObjectLocalName::raw))
                .chain(table.unique.keys().map(pbps_model::ObjectLocalName::raw))
                .chain(
                    table
                        .foreign_keys
                        .keys()
                        .map(pbps_model::ObjectLocalName::raw),
                )
                .chain(table.checks.keys().map(pbps_model::ObjectLocalName::raw))
                .map(move |name| ObjectName::new(table_name.schema.clone(), name))
        })
        .chain(
            schema
                .modules
                .iter()
                .filter(|(_, module)| dialect.declares_a_constraint(module))
                .filter_map(|(id, _)| match id {
                    // A trigger's constraint is in its table's schema.
                    ModuleId::Trigger { on, name } => {
                        Some(ObjectName::new(on.schema.clone(), name.clone()))
                    }
                    ModuleId::Named(_) | ModuleId::Routine(_) => None,
                }),
        )
        .collect();
    let reach = fallback_reach(&claimants, None, &constraint_names, &fixed_names, dialect);
    let mut reported = BTreeSet::new();
    for (k, names) in reach.iter().enumerate() {
        for claim_name in names.iter().skip(1) {
            if !declared_names.contains(claim_name) || !reported.insert(claim_name.clone()) {
                continue;
            }
            // A claimant's own remedy takes that one claimant out. It is
            // the remedy only if the name is then out of every claimant's
            // reach; otherwise only moving the declared object is. Reach may
            // over-approximate, so one claimant's failing to free the name
            // says nothing of another's: ask each that lands there. Once
            // per first choice, though: claimants meeting at one first
            // choice are alike, and each question reruns the fixpoint.
            let mut asked = BTreeSet::new();
            let freeing = (k..reach.len())
                .filter(|j| reach[*j].iter().skip(1).any(|n| n == claim_name))
                .filter(|j| asked.insert(&claimants[*j].first))
                .find(|j| {
                    !fallback_reach(
                        &claimants,
                        Some(*j),
                        &constraint_names,
                        &fixed_names,
                        dialect,
                    )
                    .iter()
                    .flatten()
                    .any(|n| n == claim_name)
                });
            let (landing, remedy) = match freeing {
                Some(j) => (j, claimants[j].relation.remedy),
                None => (k, "Rename the other object."),
            };
            let descriptor = &claimants[landing].relation.descriptor;
            let existing = &claimed[claim_name];
            problems.push(format!(
                "{} and {descriptor} may both be named `{claim_name}`: {} gives \
                 {descriptor} this name when the name it would take first is already \
                 taken, by another generated name, by a declared sequence or by a constraint, \
                 which depends on the order they are created in. {}",
                existing.descriptor,
                dialect.name(),
                remedy,
                claim_name = claim_name.shown()
            ));
        }
    }
    problems
}

/// One name the engine generates for a table, and where it retries from.
struct Claimant<'a> {
    table_name: &'a TableName,
    table: &'a Table,
    sources: pbps_model::diagnostic::ColumnSources<'a>,
    /// Its position in [`Dialect::implicit_relation_names`], which is also
    /// its position in [`Dialect::implicit_relation_fallbacks`].
    i: usize,
    relation: ImplicitRelation,
    first: ObjectName,
}

/// Every name each generated claimant can land on, in some creation order,
/// its first choice first (#1111). A claimant retries its `s`th fallback
/// only when its first choice and the fallbacks before it are all taken, so
/// it can reach that fallback when each of those names can be taken by a
/// *different* other claimant: a matching of names to claimants that reach
/// them. Grown to a fixpoint, because a fallback one claimant reaches is a
/// name another claimant's retry can meet — two groups with different first
/// choices can share a fallback, and a name only a group's own count would
/// bound is then reached by more claimants than that group has.
///
/// Each claimant's reach is judged against the others' separately, not as
/// one creation order, so it may over-approximate. With `without`, the
/// fixpoint runs as if that claimant generated nothing.
///
/// Reaches only grow, so a claimant's matching stays valid as they do: each
/// keeps its own and matches only the names added since, which keeps
/// hundreds of names meeting at one first choice cheap.
///
/// A name in `constraint_names` is taken for a claimant that yields to
/// constraints without any other claimant taking it: the constraint can be
/// created first (#1112).
/// A declared sequence's fixed name is taken for every claimant, without
/// entering the generated claimant list or acquiring a fallback (DEC-1898.1).
fn fallback_reach(
    claimants: &[Claimant<'_>],
    without: Option<usize>,
    constraint_names: &BTreeSet<ObjectName>,
    fixed_names: &BTreeSet<ObjectName>,
    dialect: &(impl Dialect + ?Sized),
) -> Vec<Vec<ObjectName>> {
    let live: Vec<usize> = (0..claimants.len())
        .filter(|k| Some(*k) != without)
        .collect();
    let mut reach: Vec<Vec<ObjectName>> = vec![Vec::new(); claimants.len()];
    let mut holders: BTreeMap<ObjectName, Vec<usize>> = BTreeMap::new();
    for &k in &live {
        reach[k].push(claimants[k].first.clone());
        holders
            .entry(claimants[k].first.clone())
            .or_default()
            .push(k);
    }
    // Per claimant: which other claimant takes which of its names, and how
    // many of its names so far are taken, by a claimant or a constraint.
    let mut takers: Vec<BTreeMap<usize, usize>> = vec![BTreeMap::new(); claimants.len()];
    let mut taken = vec![0; claimants.len()];
    loop {
        let mut grew = false;
        for &k in &live {
            let retry = reach[k].len();
            let yields = claimants[k].relation.yields_to_constraints;
            // A constraint or a fixed sequence needs no generated claimant;
            // each remaining name needs a different other claimant.
            let fixed = |name: &ObjectName| {
                fixed_names.contains(name) || (yields && constraint_names.contains(name))
            };
            let by_fixed = reach[k].iter().filter(|n| fixed(n)).count();
            if retry - by_fixed >= live.len() {
                continue;
            }
            let taker = &mut takers[k];
            while taken[k] < retry {
                let t = taken[k];
                if !fixed(&reach[k][t])
                    && !augment(t, &reach[k], k, &holders, &mut BTreeSet::new(), taker)
                {
                    break;
                }
                taken[k] += 1;
            }
            if taken[k] < retry {
                continue;
            }
            let claimant = &claimants[k];
            let Some(fallback) = u32::try_from(retry).ok().and_then(|suffix| {
                dialect
                    .implicit_relation_fallbacks_with_sources(
                        claimant.table_name,
                        claimant.table,
                        suffix,
                        claimant.sources,
                    )
                    .into_iter()
                    .nth(claimant.i)
            }) else {
                continue;
            };
            let fallback = ObjectName::new(claimant.table_name.schema.clone(), fallback);
            holders.entry(fallback.clone()).or_default().push(k);
            reach[k].push(fallback);
            grew = true;
        }
        if !grew {
            return reach;
        }
    }
}

/// Match `names[t]` to a claimant other than `k` that reaches it, moving
/// earlier matches along an augmenting path if every such claimant is
/// taken. A free one is tried first, which is nearly always there.
fn augment(
    t: usize,
    names: &[ObjectName],
    k: usize,
    holders: &BTreeMap<ObjectName, Vec<usize>>,
    seen: &mut BTreeSet<usize>,
    taker: &mut BTreeMap<usize, usize>,
) -> bool {
    let Some(reaching) = holders.get(&names[t]) else {
        return false;
    };
    if let Some(&j) = reaching
        .iter()
        .find(|&&j| j != k && !taker.contains_key(&j))
    {
        taker.insert(j, t);
        return true;
    }
    for &j in reaching {
        if j == k || !seen.insert(j) {
            continue;
        }
        if augment(taker[&j], names, k, holders, seen, taker) {
            taker.insert(j, t);
            return true;
        }
    }
    false
}

/// The whole-schema question of whether a declared constraint's name is taken
/// in its schema, on an engine that keeps constraints in one namespace with
/// tables, views, routines and triggers (issue #496).
///
/// `false` from [`Dialect::constraints_share_namespace_with_tables`] means
/// there is nothing to check, the same short-circuit [`check_index_names`]
/// takes. The namespace is seeded with every table and every module that
/// shares it, and then each table's named primary key, unique constraints,
/// foreign keys and checks are folded in, each checked against everything
/// already claimed.
///
/// Two constraints of **one** table sharing a name are left to
/// [`Table::constraint_name_conflicts`], which every dialect's
/// `validate_table` runs, so one defect is not reported twice (issue #498's
/// reasoning). A constraint named after its own table is reported here: the
/// table-local rule does not compare against the table's name.
///
/// Compared exactly. Validation runs offline and cannot know the database's
/// collation. A pair that differs only in a way a case- or accent-insensitive
/// collation folds is still refused by the engine, loudly and before anything
/// else of the statement runs; this rule exists so that the exact pair, which
/// no collation separates, is refused before a plan is written.
pub fn check_constraint_names(schema: &Schema, dialect: &(impl Dialect + ?Sized)) -> Vec<String> {
    if !dialect.constraints_share_namespace_with_tables() {
        return Vec::new();
    }
    /// A name already taken, by what, and — for a constraint — which table's
    /// own rule already compares it.
    struct Claim<'a> {
        descriptor: String,
        constraint_of: Option<&'a TableName>,
    }
    let mut claimed: BTreeMap<ObjectName, Claim<'_>> = BTreeMap::new();
    for name in schema.tables.keys() {
        claimed.insert(
            name.clone(),
            Claim {
                descriptor: format!("table `{name}`", name = name.shown()),
                constraint_of: None,
            },
        );
    }
    for (id, module) in &schema.modules {
        if dialect.shares_namespace_with_tables(module.kind) {
            claimed.insert(
                id.object_name(),
                Claim {
                    descriptor: format!("{} `{id}`", module.kind, id = id.shown()),
                    constraint_of: None,
                },
            );
        }
    }
    let mut problems = Vec::new();
    for (table_name, table) in &schema.tables {
        let named = table
            .primary_key
            .as_ref()
            .and_then(|pk| pk.name.as_ref().map(pbps_model::ObjectLocalName::raw))
            .map(|name| (name, "primary key"))
            .into_iter()
            .chain(table.unique.keys().map(|n| (n.raw(), "unique constraint")))
            .chain(table.foreign_keys.keys().map(|n| (n.raw(), "foreign key")))
            .chain(table.checks.keys().map(|n| (n.raw(), "check constraint")));
        for (name, kind) in named {
            let claim_name = ObjectName::new(table_name.schema.clone(), name);
            let descriptor = format!(
                "{kind} `{table_name}.{name}`",
                name = pbps_model::escape::Escaped(name),
                table_name = table_name.shown()
            );
            let claim = Claim {
                descriptor: descriptor.clone(),
                constraint_of: Some(table_name),
            };
            if let Some(existing) = claimed.insert(claim_name.clone(), claim) {
                if existing.constraint_of == Some(table_name) {
                    continue;
                }
                problems.push(format!(
                    "{} and {descriptor} are both named `{claim_name}`; {} keeps tables, views, \
                     routines, triggers and constraints in one namespace per schema, so it can \
                     hold only one of them",
                    existing.descriptor,
                    dialect.name(),
                    claim_name = claim_name.shown()
                ));
            }
        }
    }
    problems
}

/// Render the dialect's session setup and statements in execution order.
///
/// Taking the dialect, rather than just its separator, keeps a new script
/// caller from omitting settings the deployment connection already establishes.
/// `zone` is the target's session time zone, pinned with the rest (DEC-1916.1).
/// Render only this engine's immutable lowered sequence. The renderer cannot accept a replaceable raw statement vector.
pub fn render_script<D: Dialect + ?Sized>(
    plan: &lower::LoweredPlan<D>,
    dialect: &D,
    zone: &SessionZone,
) -> Result<String, DialectError> {
    render_statements(plan.statements(), dialect, zone)
}

/// A certified script with bootstrap's fixed prerequisite guard. Preparing
/// it preserves the old early refusal; rendering later uses the target zone.
/// Neither a raw statement nor a different engine can replace its contents.
///
/// ```compile_fail
/// fn forge(plan: pbps_dialect::lower::LoweredPlan<pbps_dialect::MinimalDialect>) {
///     let _ = pbps_dialect::BootstrapScript { plan, guard: None };
/// }
/// ```
pub struct BootstrapScript<D: ?Sized> {
    plan: lower::LoweredPlan<D>,
    guard: Option<Statement>,
}

/// Keeps bootstrap's existing prelude outside operation groups. The only
/// added SQL is the engine's declaration-derived guard; there is no raw SQL
/// parameter or way to turn this script into an executable lowered plan.
pub fn prepare_bootstrap_script<D: PlanDialect>(
    plan: &lower::LoweredPlan<D>,
    dialect: &D,
    schema: &Schema,
    trusted: &BTreeSet<pbps_model::RoleName>,
) -> Result<BootstrapScript<D>, DialectError> {
    Ok(BootstrapScript {
        plan: plan.clone(),
        guard: dialect.bootstrap_guard(schema, trusted)?,
    })
}

impl<D: Dialect + ?Sized> BootstrapScript<D> {
    pub fn render(&self, dialect: &D, zone: &SessionZone) -> Result<String, DialectError> {
        let statements: Vec<_> = self
            .guard
            .iter()
            .cloned()
            .chain(self.plan.statements().iter().cloned())
            .collect();
        render_statements(&statements, dialect, zone)
    }
}

fn render_statements(
    statements: &[Statement],
    dialect: &(impl Dialect + ?Sized),
    zone: &SessionZone,
) -> Result<String, DialectError> {
    if statements.iter().any(|s| s.drop_guard.is_some()) {
        return Err(DialectError::Invalid {
            dialect: dialect.name(),
            message:
                "standalone SQL export cannot execute a vetted row requirement; use plan/apply"
                    .into(),
        });
    }
    // Run by hand with foreign keys on, dropping the table deletes the rows
    // that cascade from it, and nothing asks afterwards.
    if statements.iter().any(|s| s.rebuild.is_some()) {
        return Err(DialectError::Invalid {
            dialect: dialect.name(),
            message: "standalone SQL export cannot open the transaction a table rebuild needs; \
                      use plan/apply"
                .into(),
        });
    }
    // A script neither asks what stands before each statement nor turns the
    // switch off where one fails.
    if statements.iter().any(|s| s.schema_edit.is_some()) {
        return Err(DialectError::Invalid {
            dialect: dialect.name(),
            message: "standalone SQL export cannot run the checks an edit of a table's stored \
                      types needs; use plan/apply"
                .into(),
        });
    }
    let Some(pins) = dialect
        .session_pins(zone)
        .filter(|_| !statements.is_empty())
    else {
        return Ok(render_batches(statements, dialect.batch_separator()));
    };
    let prepared: Vec<_> = std::iter::once(Statement::new(pins).own_batch())
        .chain(statements.iter().cloned())
        .collect();
    Ok(format!(
        "-- Execute statements/batches in order, not as one query.\n\
         -- Session settings must take effect before the following SQL is parsed.\n\n{}",
        render_batches(&prepared, dialect.batch_separator())
    ))
}

fn render_batches(statements: &[Statement], separator: Option<&str>) -> String {
    let mut out = String::new();
    let mut previous_own_batch = false;
    for (i, s) in statements.iter().enumerate() {
        if i > 0 {
            if let Some(sep) = separator
                && (s.own_batch || previous_own_batch)
            {
                out.push_str(sep);
                out.push('\n');
            }
            out.push('\n');
        }
        out.push_str(&s.sql);
        out.push('\n');
        // What the executor runs after the vet, in the same transaction or
        // step, is part of what the reader approves: a domain's checks are
        // added `NOT VALID` above and validated here, which scans every row
        // holding locks until commit. The executor keeps its order (vet, then
        // this); the script only shows it where it runs (DEC-1635.8).
        if let Some(tail) = s
            .declared_type
            .as_ref()
            .and_then(|declared| declared.after_vet.as_deref())
        {
            out.push_str(
                "\n-- pbps vets the bound code of this declaration at this point, then runs:\n",
            );
            out.push_str(tail);
            out.push('\n');
        }
        previous_own_batch = s.own_batch;
    }
    out
}

#[cfg(test)]
mod tests {
    use pbps_model::{CheckConstraint, Index, IndexColumn, PrimaryKey, UniqueConstraint};

    use super::*;
    use pbps_model::ConstraintChange;
    use pbps_model::IndexChange;
    use pbps_model::TableChange;
    use pbps_model::TypeValueChange;

    /// A domain rebuild's retype carries the risk of its base change beside
    /// the rebuild's, and only when the base changes (DEC-1635.9).
    #[test]
    fn a_rebuild_retype_takes_the_risk_of_its_base_change_and_none_without_one() {
        let retype = |base_change: Option<Box<(ColumnType, ColumnType)>>| {
            Change::TypeValue(TypeValueChange::EnumRebuild {
                uid: "y_000002".parse().unwrap(),
                name: "app.d".parse().unwrap(),
                tmp: "app.tmp".parse().unwrap(),
                step: pbps_model::EnumRebuildStep::Retype {
                    column_uid: "c_aaaaaa".parse().unwrap(),
                    column: pbps_model::TableName::new("app", "t").column("v"),
                    to: ColumnType::reference("app.d".parse().unwrap()),
                    array: false,
                    values: Box::new(match base_change {
                        Some(pair) => pbps_model::ValueChange::Cast {
                            from: pair.0,
                            to: pair.1,
                            arrays: 0,
                            using: None,
                        },
                        None => pbps_model::ValueChange::cast(
                            &ColumnType::simple("text"),
                            &ColumnType::simple("text"),
                            None,
                        )
                        .unwrap(),
                    }),
                },
            })
        };
        let (text, integer): (ColumnType, ColumnType) =
            ("text".parse().unwrap(), "integer".parse().unwrap());
        let both = MinimalDialect.change_risks(&retype(Some(Box::new((text.clone(), integer)))));
        assert!(both.contains(&RiskClass::TypeRebuild) && both.contains(&RiskClass::Narrowing));
        let same = MinimalDialect.change_risks(&retype(Some(Box::new((text.clone(), text)))));
        assert_eq!(same, [RiskClass::TypeRebuild].into());
        assert_eq!(
            MinimalDialect.change_risks(&retype(None)),
            [RiskClass::TypeRebuild].into()
        );
    }

    #[test]
    fn module_documentation_is_not_a_written_definition_but_body_and_options_are() {
        let wrote = Module {
            kind: ModuleKind::View,
            description: Some("consumer report".into()),
            options: Default::default(),
            definition: "SELECT old FROM app.t".into(),
        };
        let mut read = wrote.clone();
        read.description = None;
        assert!(MinimalDialect.module_matches_declaration(&wrote, &read));
        read.definition = "SELECT 1".into();
        assert!(!MinimalDialect.module_matches_declaration(&wrote, &read));
        read.definition = wrote.definition.clone();
        read.options.schemabinding = true;
        assert!(!MinimalDialect.module_matches_declaration(&wrote, &read));
        read.options = wrote.options.clone();
        read.kind = ModuleKind::Procedure;
        assert!(!MinimalDialect.module_matches_declaration(&wrote, &read));
    }

    /// Producers render each value once; error display preserves the prose.
    #[test]
    fn a_refusal_shows_the_names_it_carries_escaped() {
        const HOSTILE: &str = "x\n\u{1b}[31mred\r\u{202e}";
        const SHOWN: &str = "x\\n\\u{1b}[31mred\\r\\u{202e}";
        let hostile = || HOSTILE.to_owned();
        let shown = || SHOWN.to_owned();
        for refusal in [
            DialectError::UnknownType {
                dialect: "pg",
                ty: hostile(),
            },
            DialectError::BadTypeArity {
                dialect: "pg",
                ty: hostile(),
                detail: shown(),
            },
            DialectError::Unsupported {
                dialect: "pg",
                feature: shown(),
            },
            DialectError::UnquotableIdent(hostile()),
            DialectError::NotBuilt {
                dialect: "pg",
                part: shown(),
            },
            DialectError::Invalid {
                dialect: "pg",
                message: format!("table `app.{SHOWN}` has no primary key"),
            },
            DialectError::ByHand {
                dialect: "pg",
                why: format!("role `{SHOWN}` is not here"),
                statement: format!("CREATE ROLE \"{HOSTILE}\";"),
            },
        ] {
            let text = refusal.to_string();
            let body = text.replace('\n', " ");
            assert!(!body.chars().any(char::is_control), "{text:?}");
            assert!(text.contains(SHOWN), "{text}");
        }
        // The one message with a layout of its own keeps it: the statement to
        // run is on a line of its own, indented, and nothing else is.
        let by_hand = DialectError::ByHand {
            dialect: "pg",
            why: "role `r` is not here".into(),
            statement: "CREATE ROLE \"r\";".into(),
        };
        assert_eq!(
            by_hand.to_string(),
            "pg: role `r` is not here. Run it by hand, then plan again:\n\n    CREATE ROLE \"r\";"
        );
        // Tool-authored text is not escaped, only the plan-carried values in it
        // (#2081): `InvalidVerbatim` is shown as it was built.
        let verbatim = DialectError::InvalidVerbatim {
            dialect: "pg",
            message: "reads a `bytea` as `\\x` followed by hex".into(),
        };
        assert_eq!(
            verbatim.to_string(),
            "pg: reads a `bytea` as `\\x` followed by hex"
        );
        // Negative: an ordinary refusal, and a Unicode name, are shown as written.
        let ordinary = DialectError::Invalid {
            dialect: "pg",
            message: "table `app.名前_ünï` has no primary key".into(),
        };
        assert_eq!(
            ordinary.to_string(),
            "pg: table `app.名前_ünï` has no primary key"
        );
    }

    #[test]
    fn prose_fields_preserve_tool_backslashes_and_individually_shown_names() {
        let role = pbps_model::RoleName::from("a\n\u{1b}[31m\u{9b}\\\u{202e}名前❤️");
        let prose = format!("role `{}` reads a bytea as `\\x`", role.shown());
        let expected =
            "pg: role `a\\n\\u{1b}[31m\\u{9b}\\\\\\u{202e}名前❤️` reads a bytea as `\\x`";
        for error in [
            DialectError::Invalid {
                dialect: "pg",
                message: prose.clone(),
            },
            DialectError::InvalidVerbatim {
                dialect: "pg",
                message: prose,
            },
        ] {
            assert_eq!(error.to_string(), expected);
            assert!(!error.to_string().chars().any(char::is_control));
        }
        let literal = pbps_model::RoleName::from(r"a\n");
        assert_ne!(role.shown().to_string(), literal.shown().to_string());
    }

    #[test]
    fn unchecked_labels_show_each_operand_once_and_preserve_tool_text() {
        for (name, shown) in [
            ("part\n\u{1b}[31m\\\u{202e}", r"part\n\u{1b}[31m\\\u{202e}"),
            ("名前_ünï❤️", "名前_ünï❤️"),
        ] {
            let change = Change::Constraint(ConstraintChange::AddCheck {
                table: TableName::new("app", name),
                name: name.into(),
                constraint: pbps_model::CheckConstraint {
                    expression: "true".into(),
                },
            });
            let unchecked = Unchecked::for_change(&change, r"tool text \x");
            assert_eq!(
                unchecked.description,
                format!("new check {shown} on app.{shown}")
            );
            assert_eq!(unchecked.reason, r"tool text \x");
            assert!(!unchecked.description.chars().any(char::is_control));
            let fallback = Unchecked::for_change(
                &Change::Index(IndexChange::DropIndex {
                    table: TableName::new("app", name),
                    name: name.into(),
                }),
                "not checked",
            );
            assert_eq!(fallback.description, format!("app.{shown}"));
        }
    }

    /// The scan finds a name in code whatever its case or brackets, and not
    /// inside a longer name, a literal or a comment: an over-approximation
    /// that may say yes wrongly and must not say no wrongly (#1174).
    #[test]
    fn may_name_reads_code_not_literals_and_ignores_case() {
        let d = MinimalDialect;
        for text in ["[a2] * 2", "A2*2", "f(a2)", "x.a2 + 1"] {
            assert!(d.may_name(text, "a2"), "{text}");
        }
        for text in ["a20 * 2", "ba2", "'a2' + x", "x -- a2\n + 1", ""] {
            assert!(!d.may_name(text, "a2"), "{text}");
        }
        assert!(!d.may_name("a2", ""));
        // A Turkish collation binds `[i]` to `İ` and `[ı]` to `I`.
        assert!(d.may_name("[i] * 2", "İ"));
        assert!(d.may_name("[ı] * 2", "I"));
        // Qualified: the schema decides, however the name is spelled.
        assert!(d.may_name_qualified("DBO . f(a) + 1", "dbo", "f"));
        assert!(!d.may_name_qualified("x.f(a)", "dbo", "f"));
        assert!(!d.may_name_qualified("f(a)", "dbo", "f"));
        assert!(!d.may_name_qualified("'dbo.f'", "dbo", "f"));
        // Exact matching shares the code/boundary scan but distinguishes
        // neighbours a case-sensitive catalog can hold together.
        assert!(d.may_name_qualified_exact("dbo . F(a)", "dbo", "F"));
        assert!(!d.may_name_qualified_exact("dbo.F(a)", "dbo", "f"));
        assert!(!d.may_name_qualified_exact("DBO.f(a)", "dbo", "f"));
        for text in ["dbo.F_extra(a)", "'dbo.F'", "x -- dbo.F\n + 1", ""] {
            assert!(!d.may_name_qualified_exact(text, "dbo", "F"), "{text}");
        }
        assert!(!d.may_name_qualified_exact("dbo.F", "", "F"));
        assert!(!d.may_name_qualified_exact("dbo.F", "dbo", ""));
        // A delimited name is stored with its closing delimiter doubled.
        assert!(d.may_name("\"a\"\"b\" * 2", "a\"b"));
    }

    fn qualified(lexicon: &Lexicon, text: &str, schema: &str, name: &str) -> bool {
        lexicon.names_qualified(text, schema, name, identifier_fold)
    }

    fn qualified_exact(lexicon: &Lexicon, text: &str, schema: &str, name: &str) -> bool {
        lexicon.names_qualified(text, schema, name, str::to_owned)
    }

    /// A delimited identifier is one name, however much of it looks like
    /// several: the match counts only when the identifier is exactly the name
    /// (#2436). Found on Northwind, where a view over `[Order Details Extended]`
    /// was ordered after, and refused a change to, `Order Details`.
    #[test]
    fn a_delimited_name_is_one_name_and_no_part_of_it_is() {
        for lexicon in [&T_SQL, &PG] {
            for text in [
                "\"Order Details\"",
                "SELECT * FROM \"Order Details\" o",
                "x.\"Order Details\".id",
                "\"ORDER details\" + 1",
            ] {
                assert!(lexicon.names(text, "Order Details"), "{text}");
            }
            for text in [
                "\"Order Details Extended\"",
                "\"My Order Details\"",
                "\"Order Details 2\"",
                "\"Order  Details\"",
                // Bare words are several names; one that needs delimiting is
                // not written without.
                "Order Details",
            ] {
                assert!(!lexicon.names(text, "Order Details"), "{text}");
            }
            // The doubled delimiter is one character of the name.
            assert!(lexicon.names("\"a\"\"b\" * 2", "a\"b"));
            assert!(!lexicon.names("\"a\"\"b\" * 2", "a"));
            assert!(!lexicon.names("\"a\"\"b\" * 2", "b"));
            assert!(!lexicon.names("\"a\"\"b\" * 2", "a\"\"b"));
            // A bare name is unaffected: it is a whole word, a part of a
            // longer word still is not it, and it is found beside a dot.
            assert!(lexicon.names("a2 * 2", "a2"));
            assert!(lexicon.names("x.a2 + f(a2)", "a2"));
            assert!(!lexicon.names("a20 * 2", "a2"));
            // Qualified.
            for text in [
                "\"dbo\".\"Order Details\"",
                "dbo . \"Order Details\" o",
                "db.dbo.\"Order Details\"",
            ] {
                assert!(qualified(lexicon, text, "dbo", "Order Details"), "{text}");
            }
            for text in [
                "\"dbo\".\"Order Details Extended\"",
                "dbo.\"Order Details Extended\"",
                "\"dbo\".\"My Order Details\"",
                "\"dbo x\".\"Order Details\"",
                "dbo.Order Details",
            ] {
                assert!(!qualified(lexicon, text, "dbo", "Order Details"), "{text}");
            }
            assert!(qualified(lexicon, "\"d\"\"o\".\"a\"\"b\"", "d\"o", "a\"b"));
            assert!(!qualified(lexicon, "\"d\"\"o\".\"a\"\"b\"", "do", "ab"));
            // The case rules: the fold ignores case, the exact scan does not.
            assert!(qualified(
                lexicon,
                "\"DBO\".\"ORDER details\"",
                "dbo",
                "Order Details"
            ));
            assert!(qualified_exact(
                lexicon,
                "\"dbo\".\"Order Details\"",
                "dbo",
                "Order Details"
            ));
            assert!(!qualified_exact(
                lexicon,
                "\"dbo\".\"ORDER Details\"",
                "dbo",
                "Order Details"
            ));
        }
    }

    /// SQL Server's brackets delimit and PostgreSQL's are an array subscript,
    /// so the same text names different things: each engine's scan reads its
    /// own delimiters (#2436).
    #[test]
    fn brackets_delimit_on_sql_server_and_subscript_on_postgresql() {
        // SQL Server: the same cases as the quoted ones, in brackets.
        assert!(T_SQL.names("[Order Details]", "Order Details"));
        assert!(T_SQL.names("SELECT * FROM [Order Details] o", "Order Details"));
        assert!(!T_SQL.names("[Order Details Extended]", "Order Details"));
        assert!(!T_SQL.names("[My Order Details]", "Order Details"));
        assert!(!T_SQL.names("Order Details", "Order Details"));
        assert!(qualified(
            &T_SQL,
            "[dbo].[Order Details]",
            "dbo",
            "Order Details"
        ));
        assert!(qualified(
            &T_SQL,
            "[dbo] . [Order Details] o",
            "dbo",
            "Order Details"
        ));
        assert!(!qualified(
            &T_SQL,
            "[dbo].[Order Details Extended]",
            "dbo",
            "Order Details"
        ));
        assert!(!qualified(
            &T_SQL,
            "dbo.[Order Details Extended]",
            "dbo",
            "Order Details"
        ));
        assert!(qualified(&T_SQL, "[dbo].f(a)", "dbo", "f"));
        assert!(qualified(&T_SQL, "DBO . [F](a)", "dbo", "f"));
        assert!(!qualified(&T_SQL, "x.f(a)", "dbo", "f"));
        assert!(qualified_exact(&T_SQL, "[dbo] . [F](a)", "dbo", "F"));
        assert!(!qualified_exact(&T_SQL, "[dbo].[F](a)", "dbo", "f"));
        // The escaped closer: `[a]]b]` is `a]b`, and the scan that dropped
        // every bracket read it as `ab`.
        assert!(T_SQL.names("[a]]b] * 2", "a]b"));
        assert!(!T_SQL.names("[a]]b] * 2", "a"));
        assert!(!T_SQL.names("[a]]b] * 2", "b"));
        assert!(!T_SQL.names("[a]]b] * 2", "a]]b"));
        assert!(qualified(&T_SQL, "[d]]o].[a]]b]", "d]o", "a]b"));
        assert!(!qualified(&T_SQL, "[d]]o].[a]]b]", "do", "ab"));
        // Two delimited names side by side are two names, not their glue.
        assert!(!T_SQL.names("[a][b]", "ab"));
        assert!(T_SQL.names("[a][b]", "b"));
        // PostgreSQL: a subscript hides nothing.
        assert!(PG.names("arr[idx + 1]", "idx"));
        assert!(PG.names("arr[i]", "i"));
        assert!(!PG.names("arr[i]", "ai"));
        assert!(!PG.names("[Order Details Extended]", "Order Details Extended"));
    }

    /// The two-part names an expression calls in code, as written, for a
    /// comparison under the database's collation (#1459); never one in a
    /// literal or a comment, one only a call separates, or one no
    /// parenthesis follows.
    #[test]
    fn qualified_calls_are_read_from_code_as_written() {
        let d = MinimalDialect;
        let names = |text: &str| d.qualified_calls(text);
        let pair = |a: &str, b: &str| (a.to_owned(), b.to_owned());
        assert_eq!(names("[dbo].[cafe]([a])"), [pair("dbo", "cafe")]);
        assert_eq!(names("DBO . f(a) + 1"), [pair("DBO", "f")]);
        assert_eq!(names("\"s\".\"f\"(a)"), [pair("s", "f")]);
        // A delimited name is stored with its closing delimiter doubled.
        assert_eq!(names("[a]]b].[c](1)"), [pair("a]b", "c")]);
        assert_eq!(names("x.y.z(1)"), [pair("y", "z")]);
        assert_eq!(names("dbo.f (a)"), [pair("dbo", "f")]);
        assert_eq!(
            names("dbo.f(a) * dbo.g(b)"),
            [pair("dbo", "f"), pair("dbo", "g")]
        );
        // Negatives.
        for text in [
            "'dbo.f'",
            "a -- dbo.f\n + 1",
            "f(a).b",
            "a * 2",
            "1.5 * a",
            "1.5e0 * a",
            "$1.5 * a",
            "[geo].Lat",
            "geo.Lat + 1",
            "x.y.z",
            "",
        ] {
            assert!(names(text).is_empty(), "{text}: {:?}", names(text));
        }
    }

    #[test]
    fn safe_type_changes_need_no_approval() {
        assert_eq!(TypeChangeRisk::Safe.risk_class(), None);
    }

    #[test]
    fn unsafe_type_changes_map_to_narrowing() {
        assert_eq!(
            TypeChangeRisk::Narrowing.risk_class(),
            Some(RiskClass::Narrowing)
        );
        assert_eq!(
            TypeChangeRisk::Incompatible.risk_class(),
            Some(RiskClass::Narrowing)
        );
    }

    fn ty(s: &str) -> ColumnType {
        s.parse().unwrap()
    }

    #[test]
    fn minimal_dialect_treats_shrinking_as_narrowing() {
        let d = MinimalDialect;
        assert_eq!(
            d.type_change_risk(&ty("nvarchar(100)"), &ty("nvarchar(50)")),
            TypeChangeRisk::Narrowing
        );
        assert_eq!(
            d.type_change_risk(&ty("nvarchar(50)"), &ty("nvarchar(100)")),
            TypeChangeRisk::Safe
        );
        assert_eq!(
            d.type_change_risk(&ty("bigint"), &ty("bigint")),
            TypeChangeRisk::Safe
        );
        assert_eq!(
            d.type_change_risk(&ty("bigint"), &ty("nvarchar(10)")),
            TypeChangeRisk::Incompatible
        );
    }

    /// A dialect with no check that needs the declared types answers the
    /// schema-aware question as the plain one, and carries the whole key
    /// (DEC-2346.1); SQL Server overrides neither.
    #[test]
    fn the_defaults_of_the_schema_aware_hooks_are_the_plain_ones() {
        let d = MinimalDialect;
        let table = Table::default();
        let name: TableName = "app.t".parse().unwrap();
        let schema = Schema {
            types: [(
                "app.e".parse().unwrap(),
                pbps_model::ManagedType::Enum {
                    values: vec!["a".into()],
                },
            )]
            .into(),
            ..Default::default()
        };
        assert_eq!(
            d.validate_table_in_schema(&name, &table, Default::default(), &schema),
            d.validate_table_sources(&name, &table, Default::default())
        );
        let key = vec![
            ("a".into(), ty("app.e")),
            ("b".into(), ty("text[]")),
            ("c".into(), ty("app.d")),
        ];
        let columns: Vec<pbps_model::ColumnName> = vec!["a".into(), "b".into(), "c".into()];
        assert_eq!(
            d.attach_scan_key(&"t_aaaaaa".parse().unwrap(), &key, &schema.types),
            columns
        );
        assert!(
            d.attach_scan_key(&"t_aaaaaa".parse().unwrap(), &[], &schema.types)
                .is_empty()
        );
    }

    /// `max` means "no upper bound", not a length of zero, so the direction must
    /// not come out backwards.
    #[test]
    fn minimal_dialect_handles_max_length() {
        let d = MinimalDialect;
        assert_eq!(
            d.type_change_risk(&ty("nvarchar(max)"), &ty("nvarchar(100)")),
            TypeChangeRisk::Narrowing
        );
        assert_eq!(
            d.type_change_risk(&ty("nvarchar(100)"), &ty("nvarchar(max)")),
            TypeChangeRisk::Safe
        );
    }

    /// What the executor runs after a type statement's vet is rendered where
    /// it runs, after the statement and before the next, behind a line that
    /// says so; a statement with no such tail renders as it always did.
    #[test]
    fn a_statements_post_vet_sql_is_rendered_after_it_and_before_the_next() {
        let mut tightening = Statement::new("ADD A NOT VALID;");
        tightening.declared_type = Some(DeclaredTypeStatement {
            uid: "y_000001".parse().unwrap(),
            name: "app.d".parse().unwrap(),
            definition: None,
            altered: true,
            after_vet: Some("VALIDATE A;".to_owned()),
        });
        let mut loosening = Statement::new("DROP B;");
        loosening.declared_type = Some(DeclaredTypeStatement {
            after_vet: None,
            ..tightening.declared_type.clone().unwrap()
        });
        let after = Statement::new("NEXT;");
        let script = render_batches(&[tightening, loosening.clone(), after.clone()], None);
        assert_eq!(
            script,
            "ADD A NOT VALID;\n\n\
             -- pbps vets the bound code of this declaration at this point, then runs:\n\
             VALIDATE A;\n\nDROP B;\n\nNEXT;\n"
        );
        // A statement with no tail is unchanged.
        assert_eq!(
            render_batches(&[loosening, after], None),
            "DROP B;\n\nNEXT;\n"
        );
    }

    /// An own-batch statement must be separated on both sides, and a dialect
    /// with no separator must render plain statements.
    #[test]
    fn scripts_put_separators_around_own_batch_statements() {
        let stmts = vec![
            Statement::new("A;"),
            Statement::new("B;").own_batch(),
            Statement::new("C;"),
            Statement::new("D;"),
        ];
        assert_eq!(
            render_batches(&stmts, Some("GO")),
            "A;\nGO\n\nB;\nGO\n\nC;\n\nD;\n"
        );
        assert_eq!(render_batches(&stmts, None), "A;\n\nB;\n\nC;\n\nD;\n");
        assert_eq!(render_batches(&[], Some("GO")), "");
        assert_eq!(
            render_statements(&stmts, &MinimalDialect, &SessionZone::utc()).unwrap(),
            render_batches(&stmts, None)
        );
        assert_eq!(
            render_statements(&[], &MinimalDialect, &SessionZone::utc()).unwrap(),
            ""
        );
    }

    /// Almost all DDL is transactional, and the default has to reflect that —
    /// but the exceptions must be sayable, or §7.5's "fails at plan time"
    /// cannot be enforced.
    #[test]
    fn statements_default_to_shared_batch_and_to_transactional() {
        let s = Statement::new("ALTER TABLE t ADD c INT");
        assert!(!s.own_batch);
        assert!(s.transactional);
        assert!(s.clone().own_batch().own_batch);
        assert!(!s.non_transactional().transactional);
    }

    /// Line endings and indentation are what separate a definition someone
    /// pasted from the same definition someone reindented. Neither is a change
    /// worth re-stating a view for.
    #[test]
    fn definition_comparison_ignores_layout_but_not_case() {
        let d = MinimalDialect;
        assert_eq!(
            d.normalize_definition("  SELECT a,\r\n       b\n  FROM t\n"),
            d.normalize_definition("SELECT a, b FROM t")
        );
        assert_ne!(
            d.normalize_definition("select a from t"),
            d.normalize_definition("SELECT a FROM t"),
            "case is meaningful inside string literals, so it is kept"
        );
    }

    /// Whitespace stops being layout the moment it is inside a literal or a
    /// quoted identifier. Collapsing it there would make two module bodies that
    /// return different rows compare equal, and the change would never be
    /// planned at all.
    #[test]
    fn whitespace_inside_a_literal_is_data() {
        let d = MinimalDialect;
        assert_ne!(
            d.normalize_definition("SELECT 'a  b'"),
            d.normalize_definition("SELECT 'a b'")
        );
        // Layout around the literal is still layout.
        assert_eq!(
            d.normalize_definition("SELECT   'a  b'\n  FROM t"),
            d.normalize_definition("SELECT 'a  b' FROM t")
        );
        // A doubled quote closes and reopens; the text after it is still inside
        // the literal, so its spacing survives too.
        assert_ne!(
            d.normalize_definition("SELECT 'it''s  here'"),
            d.normalize_definition("SELECT 'it''s here'")
        );
    }

    /// SQL Server's lexis, as `pbps-mssql` states it. Kept here so the scanner
    /// can be exercised against both shapes; each crate pins its own answers.
    const T_SQL: Lexicon = Lexicon {
        whitespace_is_ascii: false,
        quoted_identifiers: &[('[', ']'), ('"', '"')],
        escape_strings: false,
        dollar_quoted_strings: false,
        string_prefixes: &["n"],
        identifier_continues: pbps_model::module::is_regular_identifier_continue,
        reserved: never_reserved,
        unicode_identifiers: false,
    };

    /// PostgreSQL's, as `pbps-pg` states it.
    const PG: Lexicon = Lexicon {
        whitespace_is_ascii: true,
        quoted_identifiers: &[('"', '"')],
        escape_strings: true,
        dollar_quoted_strings: true,
        string_prefixes: &["u&", "e", "n", "b", "x"],
        identifier_continues: continues_ident,
        reserved: never_reserved,
        unicode_identifiers: true,
    };

    #[test]
    fn definition_layout_uses_the_engines_whitespace_class() {
        // Measured on PostgreSQL 18.6 and SQL Server 17.0.4075.5: all of
        // Unicode White_Space outside ASCII are identifier bytes on the
        // former and token separators on the latter (475).
        for ch in [
            '\u{85}', '\u{a0}', '\u{1680}', '\u{2028}', '\u{2029}', '\u{202f}', '\u{205f}',
            '\u{3000}',
        ]
        .into_iter()
        .chain('\u{2000}'..='\u{200a}')
        {
            for (wide, narrow) in [
                (format!("SELECT 1 AS x{ch}"), "SELECT 1 AS x"),
                (format!("SELECT 1 AS {ch}x"), "SELECT 1 AS x"),
                (format!("SELECT a{ch}b"), "SELECT a b"),
            ] {
                assert_ne!(
                    PG.normalize_definition(&wide),
                    PG.normalize_definition(narrow),
                    "{wide:?}"
                );
                assert_eq!(
                    T_SQL.normalize_definition(&wide),
                    T_SQL.normalize_definition(narrow),
                    "{wide:?}"
                );
            }
            // Quoting makes the same character data on both engines.
            for lexicon in [PG, T_SQL] {
                for wide in [format!("SELECT 'a{ch}b'"), format!("SELECT \"a{ch}b\"")] {
                    assert_eq!(lexicon.normalize_definition(&wide), wide);
                    assert_ne!(
                        lexicon.normalize_definition(&wide),
                        lexicon.normalize_definition(&wide.replace(ch, " "))
                    );
                }
            }
        }
        // Both engines accept all six ASCII separators, including vertical
        // tab, which Rust's is_ascii_whitespace omits.
        for ch in [' ', '\t', '\n', '\r', '\x0b', '\x0c'] {
            for lexicon in [PG, T_SQL] {
                assert_eq!(
                    lexicon.normalize_definition(&format!("{ch}SELECT{ch}{ch}1{ch}")),
                    "SELECT 1"
                );
            }
        }
    }

    /// The row of ADR-0011 Amendment 2's table that points the other way from
    /// the rest: one character, opposite meanings, and a shared default could
    /// only have been wrong for one of the two engines.
    #[test]
    fn a_bracket_is_a_quote_on_one_engine_and_a_subscript_on_the_other() {
        // A name is not layout.
        assert_ne!(
            T_SQL.normalize_definition("SELECT [a  b] FROM t"),
            T_SQL.normalize_definition("SELECT [a b] FROM t")
        );
        // A subscript is code, and a reindent inside one is not a change.
        assert_eq!(
            PG.normalize_definition("SELECT a[1  +  2] FROM t"),
            PG.normalize_definition("SELECT a[1 + 2] FROM t")
        );
    }

    /// A dollar-quoted string has no escapes at all, so nothing inside it can
    /// end it early and nothing inside it is layout. Read as code — which is
    /// what a scanner that does not know the syntax does — two bodies that
    /// return different strings compare equal and the change is never planned.
    #[test]
    fn spacing_inside_a_dollar_quoted_string_is_data() {
        assert_ne!(
            PG.normalize_definition("SELECT $tag$a  b$tag$"),
            PG.normalize_definition("SELECT $tag$a b$tag$")
        );
        // The tagless spelling, and a nested `$` that is not the closing tag.
        assert_ne!(
            PG.normalize_definition("SELECT $$a  b$$"),
            PG.normalize_definition("SELECT $$a b$$")
        );
        assert_eq!(
            PG.normalize_definition("SELECT $a$x  $b$  y$a$"),
            "SELECT $a$x  $b$  y$a$"
        );
        // The tag grammar is the engine's, which is over bytes: any character
        // outside ASCII is a tag character, including one `char::is_alphanumeric`
        // refuses. Measured on 18.6, `$á$` with a combining acute — `a` then
        // U+0301 — is a literal, and reading it as code folded the spacing
        // inside it away, which is the silent failure again.
        assert_ne!(
            PG.normalize_definition("SELECT $a\u{301}$x  y$a\u{301}$"),
            PG.normalize_definition("SELECT $a\u{301}$x y$a\u{301}$")
        );
        // The same grammar decides where the *preceding* identifier ends, and
        // a name it continues swallows the `$` that would have opened a tag.
        // Measured on 18.6, `á$tag$` is one identifier — so here the first
        // `$tag$` is part of a name and the second opens the literal, which is
        // where the two spellings differ.
        assert_ne!(
            PG.normalize_definition("SELECT a\u{301}$tag$ + $tag$x  y$tag$"),
            PG.normalize_definition("SELECT a\u{301}$tag$ + $tag$x y$tag$")
        );
        // Layout *around* one is still layout.
        assert_eq!(
            PG.normalize_definition("SELECT   $tag$a  b$tag$\n  FROM t"),
            "SELECT $tag$a  b$tag$ FROM t"
        );
    }

    /// A `$` is only a literal when it opens a tag. The tag follows the rules
    /// of an unquoted identifier, so a money literal and an identifier with a
    /// `$` in it are code — on the engine that has dollar quoting as much as on
    /// the one that has not.
    #[test]
    fn a_dollar_that_opens_no_tag_is_code() {
        for l in [PG, T_SQL] {
            assert_eq!(
                l.normalize_definition("SELECT   $1.00  + x"),
                "SELECT $1.00 + x"
            );
            assert_eq!(
                l.normalize_definition("SELECT total$   FROM t"),
                "SELECT total$ FROM t"
            );
            // Unterminated: it never becomes a tag, so the rest stays code.
            assert_eq!(l.normalize_definition("SELECT $tag  x"), "SELECT $tag x");
            // Two of them, with something between that is no tag.
            assert_eq!(
                l.normalize_definition("SELECT $1.00  +  $2.00"),
                "SELECT $1.00 + $2.00"
            );
            assert_eq!(
                l.normalize_definition("SELECT price$  ,  qty$  FROM t"),
                "SELECT price$ , qty$ FROM t"
            );
            // `$` inside a name is part of the name, not an opener: measured,
            // PostgreSQL lexes `a$b$c` as one identifier.
            assert_eq!(
                l.normalize_definition("SELECT a$b$c  ,  d  FROM t"),
                "SELECT a$b$c , d FROM t"
            );
            // A tag may not start with a digit, on either engine.
            assert_eq!(
                l.normalize_definition("SELECT $1x$a  b$1x$"),
                "SELECT $1x$a b$1x$"
            );
        }
    }

    /// `\'` does not close an `E'…'` string, so the spacing after it is still
    /// inside the literal. Measured against the engine (ADR-0011 Amendment 2):
    /// `E'it\'s  here'` is one ten-character string.
    #[test]
    fn a_backslash_escaped_quote_does_not_close_an_escape_string() {
        assert_ne!(
            PG.normalize_definition(r"SELECT E'it\'s  here'"),
            PG.normalize_definition(r"SELECT E'it\'s here'")
        );
        // `\\` is a literal backslash, so the quote after it *does* close.
        assert_eq!(
            PG.normalize_definition(r"SELECT E'a\\'   ,   'b  c'"),
            r"SELECT E'a\\' , 'b  c'"
        );
        // A doubled quote inside one stays inside it: leaving and re-entering
        // as a plain literal would disarm the backslash for the second half.
        assert_ne!(
            PG.normalize_definition(r"SELECT E'a''b\'c  d'"),
            PG.normalize_definition(r"SELECT E'a''b\'c d'")
        );
        // A piece continued across a newline takes the `E` with it, so its
        // escaped quote is data too, and the spacing after it is the
        // literal's — measured, `E'a' ⏎ 'b\'c  d'` is `ab'c  d` (#539). A
        // line comment in the gap does not end the continuation.
        for gap in ["\n", "\r\n", " -- c\n"] {
            assert_ne!(
                PG.normalize_definition(&format!(r"SELECT E'a'{gap}'b\'c  d'")),
                PG.normalize_definition(&format!(r"SELECT E'a'{gap}'b\'c d'")),
                "{gap:?}"
            );
        }
        // On one line there is no continuation: the engine refuses
        // `E'a' 'b'` as a syntax error, so the second string is not the
        // first's, and a newline turned into a space is a change.
        assert_ne!(
            PG.normalize_definition(r"SELECT E'a' 'b\'c  d'"),
            PG.normalize_definition("SELECT E'a'\n'b\\'c  d'")
        );
        // Code between the two ends it: the second string is plain again.
        assert_eq!(
            PG.normalize_definition(r"SELECT E'a' , 'b\'   ,   x  y"),
            r"SELECT E'a' , 'b\' , x y"
        );
    }

    /// The `E` has to be a token of its own. `note'x'` is an identifier and a
    /// plain string, where a backslash is an ordinary character — arming the
    /// escape rule there would run the literal past the quote that ends it.
    #[test]
    fn an_identifier_ending_in_e_does_not_arm_the_escape_rule() {
        assert_eq!(
            PG.normalize_definition(r"SELECT note'a\'   ,   x  y"),
            r"SELECT note'a\' , x y"
        );
        // Nor does an `E` that is not touching the quote.
        assert_eq!(
            PG.normalize_definition(r"SELECT E   'a\'   ,   x  y"),
            r"SELECT E 'a\' , x y"
        );
        // "Is this `E` a token of its own" is the same question about where
        // the identifier before it ends, so it is the same grammar. Measured
        // on 18.6: with `á` spelled `a` then U+0301, `áE'a\'` is the name `áe`
        // applied to the plain two-character string `a\` — the `E` stays in
        // the name, and arming the escape rule here ran the literal past its
        // closer and folded the spacing of the next one away.
        assert_eq!(
            PG.normalize_definition("SELECT a\u{301}E'a\\'   ,   'p  q'"),
            "SELECT a\u{301}E'a\\' , 'p  q'"
        );
    }

    /// The engine that has neither extension must scan exactly as it did
    /// before they existed: `E` is an alias, `$` is a character in a name, and
    /// a backslash escapes nothing.
    #[test]
    fn an_engine_without_the_extensions_reads_them_as_ordinary_code() {
        assert_eq!(
            T_SQL.normalize_definition(r"SELECT E'it\'s  here'"),
            r"SELECT E'it\'s here'"
        );
        assert_eq!(
            T_SQL.normalize_definition("SELECT $tag$a  b$tag$"),
            "SELECT $tag$a b$tag$"
        );
    }

    /// An engine that says nothing about what it can do lacks each of these
    /// things, so neutral code refuses them for it instead of giving it the
    /// answer of whichever engine it was written against (#2950).
    #[test]
    fn an_engine_that_overrides_no_capability_lacks_each_of_them() {
        let d = MinimalDialect;
        assert!(!d.rebuilds_tables());
        assert!(!d.has_extensions());
        assert!(!d.manages_row_security());
        assert!(!d.has_cross_database_dependencies());
        assert!(!d.names_relations_in_literals());
    }

    /// A `--` comment runs to the end of its line, so that line ending is
    /// structure, not layout. Collapsing it splices the next statement into the
    /// comment — and two bodies that execute differently would compare equal,
    /// which means the change is never planned.
    #[test]
    fn a_line_comment_keeps_the_newline_that_ends_it() {
        let d = MinimalDialect;
        assert_ne!(
            d.normalize_definition("SELECT 1 -- note\nUNION ALL SELECT 2"),
            d.normalize_definition("SELECT 1 -- note UNION ALL SELECT 2")
        );
        // Indentation around the comment is still only indentation.
        assert_eq!(
            d.normalize_definition("SELECT 1   --  note\n   UNION ALL SELECT 2"),
            d.normalize_definition("SELECT 1 -- note\nUNION ALL SELECT 2")
        );
    }

    #[test]
    fn line_comment_endings_preserve_literal_data_and_ignore_layout() {
        for lexicon in [Lexicon::ANSI, T_SQL, PG] {
            let expected = "SELECT 1 -- c\nWHERE x = 'a  b'";
            for ending in ["\r", "\n", "\r\n"] {
                let wide = format!("SELECT 1 -- c{ending}WHERE x = 'a  b'");
                let narrow = format!("SELECT 1 -- c{ending}WHERE x = 'a b'");
                assert_eq!(lexicon.normalize_definition(&wide), expected);
                assert_ne!(
                    lexicon.normalize_definition(&wide),
                    lexicon.normalize_definition(&narrow)
                );
            }
            for lookalike in ['\u{85}', '\u{2028}'] {
                assert_eq!(
                    lexicon
                        .normalize_definition(&format!("SELECT 1 -- c{lookalike}WHERE x = 'a  b'")),
                    "SELECT 1 -- c WHERE x = 'a b'"
                );
            }
        }
    }

    /// A block comment ends at `*/` wherever that falls, so nothing inside it
    /// is structure — but a quote inside one must not be read as opening a
    /// literal, and `/*/` must not close what it opened.
    #[test]
    fn a_block_comment_collapses_but_does_not_confuse_the_scanner() {
        let d = MinimalDialect;
        assert_eq!(
            d.normalize_definition("SELECT /* it's\n   fine */ 1"),
            d.normalize_definition("SELECT /* it's fine */ 1")
        );
        // If the opener's own `*` closed the comment, the `'` would be read as
        // starting a literal and everything after it would keep its spacing.
        assert_eq!(
            d.normalize_definition("SELECT /*/ ' */ a  b"),
            "SELECT /*/ ' */ a b"
        );
    }

    /// Block comments nest (measured: `SELECT /* a /* b */ c */ 1` returns 1),
    /// so the scanner may leave one only at the `*/` that matches its opener.
    /// Leaving at the first `*/` reads `it's here */` as code: the apostrophe
    /// opens a literal that is not there, the `'` that really opens one closes
    /// it, and the literal's spacing is folded as layout — two bodies returning
    /// different strings compare equal, and the change is never planned.
    #[test]
    fn a_nested_block_comment_ends_at_the_closer_that_matches_its_opener() {
        let d = MinimalDialect;
        assert_ne!(
            d.normalize_definition("SELECT /* outer /* inner */ it's here */ 'a  b'"),
            d.normalize_definition("SELECT /* outer /* inner */ it's here */ 'a b'")
        );
        // Inside the outer comment, layout is still only layout.
        assert_eq!(
            d.normalize_definition("SELECT /* outer\n  /* inner */\n  done */ 1"),
            "SELECT /* outer /* inner */ done */ 1"
        );
        // The overlapping spelling opens and does not close, at either depth.
        assert_eq!(
            d.normalize_definition("SELECT /*/ /*/ ' */ ' */ a  b"),
            "SELECT /*/ /*/ ' */ ' */ a b"
        );
    }

    /// A dialect that has not implemented probes must say "I checked nothing",
    /// never "nothing is wrong".
    #[test]
    fn a_dialect_without_probes_returns_none() {
        let changes = ChangeSet {
            changes: vec![pbps_model::PlannedChange::new(Change::Table(
                TableChange::DropTable {
                    uid: "t_a1b2c3".parse().unwrap(),
                    name: "dbo.customer".parse().unwrap(),
                    detach_from: None,
                },
            ))],
        };
        let ids = pbps_model::IdsFile::default();
        let names = pbps_model::plan_names::PlanNames::of(&changes.changes, &ids).unwrap();
        assert!(MinimalDialect.preflight(&names).probes.is_empty());
    }

    // ---- module identity (ADR-0009 §1) ----

    /// An engine that overloads its routines and keeps them out of the table
    /// namespace: PostgreSQL's answers, as measured in ADR-0009 §1, with the
    /// modifier-discarding normalization that goes with them.
    #[derive(Debug, Clone, Copy, Default)]
    struct OverloadingDialect;

    impl Dialect for OverloadingDialect {
        fn name(&self) -> &'static str {
            "overloading"
        }
        fn lexicon(&self) -> Lexicon {
            Lexicon::ANSI
        }
        fn normalize_type(&self, ty: &ColumnType) -> Result<ColumnType, DialectError> {
            Ok(ty.clone())
        }
        fn fold_ident<'a>(&self, ident: &'a str) -> Cow<'a, str> {
            Cow::Borrowed(ident)
        }
        fn quote_ident(&self, ident: &str) -> Result<String, DialectError> {
            Ok(ident.to_owned())
        }
        fn validate_table(&self, _n: &TableName, _t: &Table) -> Vec<DialectError> {
            Vec::new()
        }
        fn intermediate_tables(
            &self,
            _c: &Change,
            _s: Strategy,
        ) -> Result<Vec<TableName>, DialectError> {
            Ok(Vec::new())
        }
        fn shares_namespace_with_tables(&self, kind: ModuleKind) -> bool {
            matches!(kind, ModuleKind::View)
        }
        fn overloads(&self, kind: ModuleKind) -> bool {
            matches!(kind, ModuleKind::Function | ModuleKind::Procedure)
        }
        fn indexes_share_namespace_with_tables(&self) -> bool {
            true
        }
        fn constraints_share_namespace_with_tables(&self) -> bool {
            false
        }
        /// The modifiers a column keeps: `varchar(10)` and `varchar(20)` are
        /// one function to this engine, and `f(varchar)` is what it calls
        /// both. Text in, text out — the argument of a routine identity is not
        /// a column type (ADR-0009 §1).
        fn normalize_routine_arg(&self, arg: &RoutineArg) -> Result<RoutineArg, DialectError> {
            let s = arg.raw();
            let base = s.split('(').next().unwrap_or(s).trim();
            base.parse().map_err(|_| DialectError::Unsupported {
                dialect: "overloading",
                feature: format!("`{s}` as a routine argument"),
            })
        }

        crate::answers_of!(
            MinimalDialect =>
            type_change_risk, transaction_framing, probe_framing, implied_grants,
            retype_dependents, enum_rebuild_dependents, recollate_dependents,
            nullability_dependents, foreign_key_types_compatible, holds_descriptions,
            records_conversions, type_change_needs_using, collation_change_risk,
            generated_table_parts, creation_inline, scratch_text_edges_are_guesses,
            generation_column_names, generation_table_name_only, validate_module,
            trigger_table_is_in_text, trigger_names_are_database_wide, relations_have_row_types,
            keys_claim_index_name, generated_constraint_names, implicit_relation_names,
            unnamed_primary_key_name, identity_sequence_name, companion_type_names,
            declares_a_constraint, clones_to_partitions, implicit_relation_fallbacks,
            bare_name_rank, rebound_modules, schema_bound_teardown, stale_names,
            ungates_a_restated_trigger, manages_roles, changes_numbering,
            refuses_dropping_last_column, module_edit, alters_modules_in_place,
            rebuilds_tables, needs_table_rebuild, rebuild_performs, rebuild_heads, binds_foreign_keys_to_an_index,
            has_extensions, manages_row_security, puts_checks_back_unvalidated,
            has_cross_database_dependencies, names_relations_in_literals, filter_binds_expression,
            compares_names_exactly, engine_effects, expression_reads, symbolic_effects,
            symbolic_facts, creates_public_executable_routines, validate_role, validate_partition,
            intermediate_types, preflight, partition_meetings, batch_separator, session_pins,
            reads_back_at_default, declaration_notes, deprecated_types,
            partition_copy_retry, partition_copy_names, unnamed_default_class,
            replaces_proven_modules, retype_stored, rowid_column, resolved_by_name,
        );
    }

    fn module(kind: ModuleKind) -> Module {
        Module {
            kind,
            description: None,
            definition: "AS SELECT 1".to_owned(),
            options: Default::default(),
        }
    }

    fn schema_with(entries: &[(&str, ModuleKind)], tables: &[&str]) -> Schema {
        let mut schema = Schema::default();
        for t in tables {
            schema.tables.insert(t.parse().unwrap(), Table::default());
        }
        for (id, kind) in entries {
            schema.modules.insert(id.parse().unwrap(), module(*kind));
        }
        schema
    }

    /// A partition names a declared, partitioned, unpartitioned-itself
    /// parent, with one value per key column at each end, at most one default
    /// per parent, and no grant of its own (#1170).
    #[test]
    fn a_partition_needs_its_parent_and_its_key() {
        use pbps_model::{BoundDatum as D, PartitionBound as B};
        let partitioned = |key: &[&str]| Table {
            partition_by: Some(pbps_model::PartitionBy {
                external: false,
                columns: key.iter().map(|k| (*k).into()).collect(),
                strategy: Default::default(),
            }),
            ..Default::default()
        };
        let of = |parent: &str, bound: B| Table {
            partition_of: Some(pbps_model::PartitionOf {
                parent: parent.parse().unwrap(),
                bound,
                columns: Default::default(),
            }),
            ..Default::default()
        };
        let one = |v: &str| B::Range {
            from: vec![D::Value(v.into())],
            to: vec![D::MaxValue],
        };
        let mut ok = Schema::default();
        ok.tables
            .insert("app.p".parse().unwrap(), partitioned(&["a"]));
        ok.tables
            .insert("app.p1".parse().unwrap(), of("app.p", one("1")));
        ok.tables
            .insert("app.p2".parse().unwrap(), of("app.p", B::Default));
        assert!(
            check_partitions(&ok).is_empty(),
            "{:?}",
            check_partitions(&ok)
        );

        let mut cases: Vec<(&str, Schema)> = Vec::new();
        let mut missing = ok.clone();
        missing
            .tables
            .insert("app.q1".parse().unwrap(), of("app.q", B::Default));
        cases.push(("which is not declared", missing));
        let mut plain = ok.clone();
        plain
            .tables
            .insert("app.q".parse().unwrap(), Table::default());
        plain
            .tables
            .insert("app.q1".parse().unwrap(), of("app.q", B::Default));
        cases.push(("declares no `partition_by`", plain));
        let mut nested = ok.clone();
        let mut middle = of("app.p", one("5"));
        middle.partition_by = Some(pbps_model::PartitionBy {
            external: false,
            columns: vec!["a".into()],
            strategy: Default::default(),
        });
        nested.tables.insert("app.p3".parse().unwrap(), middle);
        nested
            .tables
            .insert("app.p31".parse().unwrap(), of("app.p3", B::Default));
        cases.push(("nested partitioning", nested));
        let mut short = ok.clone();
        short
            .tables
            .insert("app.p".parse().unwrap(), partitioned(&["a", "b"]));
        cases.push(("one value per key column", short));
        let mut defaults = ok.clone();
        defaults
            .tables
            .insert("app.p3".parse().unwrap(), of("app.p", B::Default));
        cases.push(("both the default partition", defaults));
        for (expected, schema) in cases {
            let found = check_partitions(&schema);
            assert!(
                found.iter().any(|p| p.contains(expected)),
                "{expected}: {found:?}"
            );
        }
        // A grant on the parent and one on a partition are each their own,
        // as on any table (#1579).
        let mut granted = ok.clone();
        let mut role = pbps_model::Role::default();
        for target in ["app.p", "app.p1"] {
            role.grants.insert(
                pbps_model::GrantTarget::Object(target.parse().unwrap()),
                Default::default(),
            );
        }
        granted.roles.insert("reader".into(), role);
        assert!(check_partitions(&granted).is_empty());
    }

    /// LIST and HASH trees are held to what the engine takes, measured on 16
    /// and 18 (#1632, DEC-1632.1): a LIST key of one column, values no two
    /// partitions share, a bound of its parent's kind, no DEFAULT under HASH,
    /// a key of at most 32 columns, a remainder below its modulus, a modulus
    /// the engine's int takes, moduli each a factor of the next, and hash
    /// partitions that do not overlap. A DEFAULT under LIST, NULL in one list,
    /// and hash partitions of mixed moduli that do not overlap are accepted.
    #[test]
    fn list_and_hash_partitions_are_held_to_what_the_engine_takes() {
        use pbps_model::{ListDatum as L, PartitionBound as B, PartitionStrategy as S};
        let partitioned = |strategy: S, key: &[&str]| Table {
            partition_by: Some(pbps_model::PartitionBy {
                external: false,
                columns: key.iter().map(|k| (*k).into()).collect(),
                strategy,
            }),
            ..Default::default()
        };
        let of = |parent: &str, bound: B| Table {
            partition_of: Some(pbps_model::PartitionOf {
                parent: parent.parse().unwrap(),
                bound,
                columns: Default::default(),
            }),
            ..Default::default()
        };
        let list = |values: &[Option<&str>]| B::List {
            values: values
                .iter()
                .map(|v| v.map_or(L::Null, |v| L::Value(v.into())))
                .collect(),
        };
        let hash = |modulus, remainder| B::Hash { modulus, remainder };
        // Only the key's width is asked, so one column name repeated serves.
        const WIDE: &str = "k";
        let schema = |tables: Vec<(&str, Table)>| {
            let mut s = Schema::default();
            for (name, t) in tables {
                s.tables.insert(name.parse().unwrap(), t);
            }
            s
        };
        let ok = schema(vec![
            ("app.l", partitioned(S::List, &["k"])),
            ("app.l1", of("app.l", list(&[Some("a"), Some("b")]))),
            ("app.l2", of("app.l", list(&[None, Some("c")]))),
            ("app.ld", of("app.l", B::Default)),
            ("app.h", partitioned(S::Hash, &["a", "b"])),
            ("app.h0", of("app.h", hash(4, 0))),
            ("app.h1", of("app.h", hash(2, 1))),
            ("app.h2", of("app.h", hash(4, 2))),
            // The widest key the engine takes.
            ("app.w", partitioned(S::Hash, &[WIDE; 32])),
            // The largest modulus the engine takes.
            ("app.g", partitioned(S::Hash, &["a"])),
            ("app.g0", of("app.g", hash(2_147_483_647, 2_147_483_646))),
        ]);
        assert!(
            check_partitions(&ok).is_empty(),
            "{:?}",
            check_partitions(&ok)
        );
        let with = |extra: Vec<(&str, Table)>| {
            let mut s = ok.clone();
            for (name, t) in extra {
                s.tables.insert(name.parse().unwrap(), t);
            }
            s
        };
        for (expected, schema) in [
            (
                "a LIST key is one column",
                with(vec![("app.l", partitioned(S::List, &["k", "j"]))]),
            ),
            (
                "both take 'b'",
                with(vec![("app.l3", of("app.l", list(&[Some("b")])))]),
            ),
            (
                "both take NULL",
                with(vec![("app.l3", of("app.l", list(&[None])))]),
            ),
            (
                "a LIST partition of no values",
                with(vec![("app.l3", of("app.l", list(&[])))]),
            ),
            (
                "bounded as a HASH partition",
                with(vec![("app.l3", of("app.l", hash(2, 0)))]),
            ),
            (
                "bounded as a LIST partition",
                with(vec![("app.h3", of("app.h", list(&[Some("x")])))]),
            ),
            (
                "partitioned by HASH and takes none",
                with(vec![("app.hd", of("app.h", B::Default))]),
            ),
            (
                "a remainder below it",
                with(vec![("app.h3", of("app.h", hash(4, 4)))]),
            ),
            (
                "each modulus must be a factor",
                with(vec![("app.h3", of("app.h", hash(3, 2)))]),
            ),
            (
                "both take rows of `app.h`",
                with(vec![("app.h3", of("app.h", hash(8, 5)))]),
            ),
            (
                "partitioned over 33 columns, and PostgreSQL partitions over at most 32",
                with(vec![("app.w", partitioned(S::Hash, &[WIDE; 33]))]),
            ),
            (
                "partitioned over 33 columns, and PostgreSQL partitions over at most 32",
                with(vec![("app.w", partitioned(S::Range, &[WIDE; 33]))]),
            ),
            (
                "PostgreSQL takes a modulus up to 2147483647",
                with(vec![("app.g1", of("app.g", hash(2_147_483_648, 0)))]),
            ),
        ] {
            let found = check_partitions(&schema);
            assert!(
                found.iter().any(|p| p.contains(expected)),
                "{expected}: {found:?}"
            );
        }
    }

    /// A history table takes a name in the schema's namespace although no
    /// declaration lists it as a table: a declared table, another table's
    /// history, or a module sharing that namespace under the same name is
    /// refused, and a history named apart from all of them is not (#1176).
    #[test]
    fn a_history_name_something_else_holds_is_refused() {
        let versioned = |history: &str| Table {
            system_time: Some(pbps_model::SystemTime {
                start: "vf".into(),
                end: "vt".into(),
                hidden: false,
                versioning: Some(pbps_model::SystemVersioning {
                    history: history.parse().unwrap(),
                    retention: None,
                }),
            }),
            ..Default::default()
        };
        let mut schema = schema_with(&[("app.v", ModuleKind::View)], &["app.other"]);
        schema
            .tables
            .insert("app.a".parse().unwrap(), versioned("hist.a_history"));
        assert!(
            check_history_names(&schema, &MinimalDialect).is_empty(),
            "{:?}",
            check_history_names(&schema, &MinimalDialect)
        );
        // A period alone has no history to collide.
        let mut period_only = versioned("app.other");
        period_only.system_time.as_mut().unwrap().versioning = None;
        schema.tables.insert("app.p".parse().unwrap(), period_only);
        assert!(check_history_names(&schema, &MinimalDialect).is_empty());
        // A named constraint takes a name there too, where the engine says so.
        schema
            .tables
            .get_mut(&"app.other".parse().unwrap())
            .unwrap()
            .checks
            .insert(
                "ck_other".into(),
                pbps_model::CheckConstraint {
                    expression: "1 = 1".into(),
                },
            );
        assert!(check_history_names(&schema, &MinimalDialect).is_empty());
        for (history, says) in [
            ("app.other", "also declared as a table"),
            ("hist.a_history", "both name `hist.a_history`"),
            ("app.v", "also declared as a view"),
            (
                "app.ck_other",
                "also declared as a constraint of `app.other`",
            ),
        ] {
            let mut clash = schema.clone();
            clash
                .tables
                .insert("app.b".parse().unwrap(), versioned(history));
            let problems = check_history_names(&clash, &MinimalDialect);
            assert!(
                problems.len() == 1 && problems[0].contains(says),
                "{history}: {problems:?}"
            );
        }
    }

    /// A foreign key to another table's declared history is refused, naming
    /// both tables, and one to an ordinary undeclared table, or to the
    /// versioned table itself, is not (#1513).
    #[test]
    fn a_foreign_key_to_a_declared_history_is_refused() {
        let mut versioned = Table {
            system_time: Some(pbps_model::SystemTime {
                start: "vf".into(),
                end: "vt".into(),
                hidden: false,
                versioning: Some(pbps_model::SystemVersioning {
                    history: "hist.a_history".parse().unwrap(),
                    retention: None,
                }),
            }),
            ..Default::default()
        };
        let fk = |to: &str| pbps_model::ForeignKey {
            columns: vec!["a_id".into()],
            references_table: to.parse().unwrap(),
            references_columns: vec!["id".into()],
            on_delete: Default::default(),
            on_update: Default::default(),
        };
        let with = |to: &str| {
            let mut schema = Schema::default();
            schema
                .tables
                .insert("app.a".parse().unwrap(), versioned.clone());
            let mut child = Table::default();
            child.foreign_keys.insert("fk_child_a".into(), fk(to));
            schema.tables.insert("app.child".parse().unwrap(), child);
            schema
        };
        for to in ["app.a", "app.elsewhere", "hist.other_history"] {
            let problems = check_history_references(&with(to), &MinimalDialect);
            assert!(problems.is_empty(), "{to}: {problems:?}");
        }
        let problems = check_history_references(&with("hist.a_history"), &MinimalDialect);
        assert!(
            problems.len() == 1
                && problems[0].contains("`fk_child_a` on `app.child`")
                && problems[0].contains("`hist.a_history`, the history table of `app.a`")
                && problems[0].contains("no key a foreign key can reference"),
            "{problems:?}"
        );
        assert!(!problems[0].contains("declared as"), "{problems:?}");
        // A case variant is one name only where the database says so
        // (#1625): offline it is not refused, and under a `same` that joins
        // it, it is, naming the history as declared.
        let variant = with("hist.A_History");
        assert!(check_history_references(&variant, &MinimalDialect).is_empty());
        let folded = |a: &TableName, b: &TableName| {
            a.raw().to_string().to_lowercase() == b.raw().to_string().to_lowercase()
        };
        let problems = history_references_under(&variant, &MinimalDialect, folded);
        assert!(
            problems.len() == 1
                && problems[0]
                    .contains("references `hist.A_History`, the history table of `app.a`")
                && problems[0].contains("(declared as `hist.a_history`"),
            "{problems:?}"
        );
        // Negative: a `same` that joins nothing else refuses nothing else.
        for to in ["app.a", "app.elsewhere", "hist.other_history"] {
            assert!(
                history_references_under(&with(to), &MinimalDialect, folded).is_empty(),
                "{to}"
            );
        }
        // A versioned table's own key to its history is refused the same way.
        versioned
            .foreign_keys
            .insert("fk_self".into(), fk("hist.a_history"));
        let mut schema = Schema::default();
        schema.tables.insert("app.a".parse().unwrap(), versioned);
        assert_eq!(check_history_references(&schema, &MinimalDialect).len(), 1);
    }

    /// An INSTEAD OF trigger is refused on a versioned table, by its timing
    /// in code and not by a word in a comment, and an AFTER trigger, or one on
    /// a table with a period alone, is not (#1176).
    #[test]
    fn an_instead_of_trigger_is_refused_only_on_a_versioned_table() {
        let table = |versioned: bool| Table {
            system_time: Some(pbps_model::SystemTime {
                start: "vf".into(),
                end: "vt".into(),
                hidden: false,
                versioning: versioned.then(|| pbps_model::SystemVersioning {
                    history: "app.t_history".parse().unwrap(),
                    retention: None,
                }),
            }),
            ..Default::default()
        };
        let with_trigger = |versioned: bool, definition: &str| {
            let mut schema = Schema::default();
            schema
                .tables
                .insert("app.t".parse().unwrap(), table(versioned));
            schema.modules.insert(
                ModuleId::Trigger {
                    on: "app.t".parse().unwrap(),
                    name: "tr".into(),
                },
                Module {
                    definition: definition.into(),
                    ..module(ModuleKind::Trigger)
                },
            );
            check_system_time_triggers(&schema, &MinimalDialect)
        };
        for definition in [
            "INSTEAD OF INSERT AS SELECT 1",
            "instead  of delete as select 1",
            "WITH EXECUTE AS OWNER INSTEAD OF UPDATE AS SELECT 1",
        ] {
            let problems = with_trigger(true, definition);
            assert!(
                problems.len() == 1 && problems[0].contains("is INSTEAD OF"),
                "{definition}: {problems:?}"
            );
            assert!(with_trigger(false, definition).is_empty(), "{definition}");
        }
        for definition in [
            "AFTER INSERT AS SELECT 1",
            "FOR UPDATE AS SELECT 1 -- not INSTEAD OF",
            "AFTER DELETE AS SELECT 'INSTEAD OF'",
            "/* INSTEAD OF */ AFTER INSERT AS SELECT 1",
        ] {
            assert!(with_trigger(true, definition).is_empty(), "{definition}");
        }
    }

    /// Whether a module competes with a table for its name is the engine's
    /// answer: SQL Server keeps every kind in `sys.objects`, PostgreSQL keeps
    /// views in `pg_class` with tables and routines in `pg_proc`.
    #[test]
    fn a_name_a_table_holds_is_refused_only_where_the_kind_shares_its_namespace() {
        let clash = schema_with(&[("app.customer", ModuleKind::View)], &["app.customer"]);
        assert!(
            check_module_names(&clash, &MinimalDialect)[0].contains("one namespace"),
            "{:?}",
            check_module_names(&clash, &MinimalDialect)
        );
        assert!(
            check_module_names(&clash, &OverloadingDialect)[0].contains("one namespace"),
            "a view shares the table namespace on both"
        );

        // A routine of that name does not, where routines have their own.
        let routine = schema_with(
            &[("app.customer(integer)", ModuleKind::Function)],
            &["app.customer"],
        );
        assert!(
            check_module_names(&routine, &OverloadingDialect).is_empty(),
            "{:?}",
            check_module_names(&routine, &OverloadingDialect)
        );
    }

    /// A routine declared without the argument list its engine needs is a problem
    /// that needs no second holder, so a command asking only about collisions
    /// leaves it out, while `validate`'s list keeps it, in its order and words.
    #[test]
    fn a_routine_shape_is_no_collision_and_validate_still_lists_it() {
        let schema = schema_with(
            &[
                ("app.customer", ModuleKind::View),
                ("app.f", ModuleKind::Function),
            ],
            &["app.customer"],
        );
        let all = check_module_names(&schema, &OverloadingDialect);
        assert_eq!(all.len(), 2, "{all:?}");
        assert!(all.iter().any(|p| p.contains("without an argument list")));
        let collisions = module_name_problems(&schema, &OverloadingDialect).0;
        assert_eq!(collisions.len(), 1, "{collisions:?}");
        assert!(collisions[0].contains("one namespace"), "{collisions:?}");
        assert!(all.contains(&collisions[0]));
        // Negative: with no table of that name the one problem left is the shape.
        let alone = schema_with(&[("app.f", ModuleKind::Function)], &[]);
        assert!(
            module_name_problems(&alone, &OverloadingDialect)
                .0
                .is_empty()
        );
        assert_eq!(check_module_names(&alone, &OverloadingDialect).len(), 1);
    }

    /// Two modules can now hold one name — `ModuleId` distinguishes a trigger
    /// by its table and a routine by its signature — and on an engine that
    /// keeps them all in one namespace per schema, that is a pair of objects
    /// the engine cannot both have. The `ObjectName` key used to make this
    /// unrepresentable; nothing does now, so the check has to.
    #[test]
    fn two_modules_with_one_name_are_refused_where_they_share_a_namespace() {
        let two_triggers = schema_with(
            &[
                ("app.orders.audit", ModuleKind::Trigger),
                ("app.customers.audit", ModuleKind::Trigger),
            ],
            &[],
        );
        let problems = check_module_names(&two_triggers, &MinimalDialect);
        assert!(
            problems[0].contains("one namespace"),
            "an engine with one namespace accepted two `app.audit`: {problems:?}"
        );
        // Both identities are named, because "one of these is wrong" is not a
        // finding anyone can act on.
        assert!(problems[0].contains("app.orders.audit"), "{problems:?}");
        assert!(problems[0].contains("app.customers.audit"), "{problems:?}");

        // A trigger and a view competing for the same name is the same fault.
        let mixed = schema_with(
            &[
                ("app.orders.audit", ModuleKind::Trigger),
                ("app.audit", ModuleKind::View),
            ],
            &[],
        );
        assert!(
            check_module_names(&mixed, &MinimalDialect)[0].contains("one namespace"),
            "{:?}",
            check_module_names(&mixed, &MinimalDialect)
        );

        // Where the kinds have namespaces of their own, both pairs are two
        // real objects and neither is a finding: a trigger belongs to its
        // table, and a view is not in the trigger namespace at all.
        assert!(
            check_module_names(&two_triggers, &OverloadingDialect).is_empty(),
            "{:?}",
            check_module_names(&two_triggers, &OverloadingDialect)
        );
        assert!(
            check_module_names(&mixed, &OverloadingDialect).is_empty(),
            "{:?}",
            check_module_names(&mixed, &OverloadingDialect)
        );
    }

    /// A signature on an engine where the kind does not overload names an
    /// object that engine cannot have, and the message says what to write
    /// instead.
    /// Where the kind overloads, the engine identifies every routine by its
    /// argument types — the one taking none as `app.f()` — so a bare name is
    /// a key the read-back never carries, and the same routine would plan as
    /// a drop and a create. A view is named, on either engine.
    #[test]
    fn a_bare_name_is_refused_where_the_kind_overloads() {
        let bare = schema_with(&[("app.f", ModuleKind::Function)], &[]);
        let problems = check_module_names(&bare, &OverloadingDialect);
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(problems[0].contains("`app.f()`"), "{problems:?}");
        assert!(check_module_names(&bare, &MinimalDialect).is_empty());

        let spelled = schema_with(&[("app.f()", ModuleKind::Function)], &[]);
        assert!(check_module_names(&spelled, &OverloadingDialect).is_empty());
        let view = schema_with(&[("app.v", ModuleKind::View)], &[]);
        assert!(check_module_names(&view, &OverloadingDialect).is_empty());
    }

    #[test]
    fn a_signature_is_refused_where_the_kind_does_not_overload() {
        let signed = schema_with(&[("app.f(integer)", ModuleKind::Function)], &[]);
        let problems = check_module_names(&signed, &MinimalDialect);
        assert!(problems[0].contains("does not overload"), "{problems:?}");
        assert!(problems[0].contains("`app.f`"), "{problems:?}");
        assert!(check_module_names(&signed, &OverloadingDialect).is_empty());

        // And a view is not a thing that overloads anywhere.
        let signed_view = schema_with(&[("app.v(integer)", ModuleKind::View)], &[]);
        assert!(
            check_module_names(&signed_view, &OverloadingDialect)[0].contains("does not overload"),
            "{:?}",
            check_module_names(&signed_view, &OverloadingDialect)
        );
    }

    /// Routine identity is not column identity: the modifiers `normalize_type`
    /// keeps are the ones the engine discards when it identifies a routine
    /// (ADR-0009 §1, measured). The default leaves the argument alone, which is
    /// only ever asked where nothing overloads.
    #[test]
    fn routine_argument_normalization_is_not_column_normalization() {
        let arg: RoutineArg = "varchar(10)".parse().unwrap();
        let ty: ColumnType = "varchar(10)".parse().unwrap();
        assert_eq!(
            OverloadingDialect.normalize_routine_arg(&arg).unwrap(),
            "varchar".parse::<RoutineArg>().unwrap()
        );
        assert_eq!(OverloadingDialect.normalize_type(&ty).unwrap(), ty);
        assert_eq!(MinimalDialect.normalize_routine_arg(&arg).unwrap(), arg);
    }

    fn table() -> Table {
        Table::default()
    }

    fn with_index(mut table: Table, name: &str) -> Table {
        table.indexes.insert(
            name.into(),
            Index {
                columns: vec![IndexColumn {
                    key: pbps_model::IndexKey::Column("n".into()),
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
            },
        );
        table
    }

    fn with_primary_key(mut table: Table, name: &str) -> Table {
        table.primary_key = Some(PrimaryKey {
            name: Some(name.into()),
            columns: vec!["n".into()],
            storage_parameters: Default::default(),
            filegroup: None,
        });
        table
    }

    fn with_unique(mut table: Table, name: &str) -> Table {
        table.unique.insert(
            name.into(),
            UniqueConstraint {
                columns: vec!["n".into()],
                storage_parameters: Default::default(),
                filegroup: None,
            },
        );
        table
    }

    fn with_check(mut table: Table, name: &str) -> Table {
        table.checks.insert(
            name.into(),
            CheckConstraint {
                expression: "n > 0".to_owned(),
            },
        );
        table
    }

    fn schema_of(tables: &[(&str, Table)]) -> Schema {
        let mut schema = Schema::default();
        for (name, table) in tables {
            schema.tables.insert(name.parse().unwrap(), table.clone());
        }
        schema
    }

    fn with_foreign_key(mut table: Table, name: &str) -> Table {
        table.foreign_keys.insert(
            name.into(),
            pbps_model::ForeignKey {
                columns: vec!["n".into()],
                references_table: "coll.parent".parse().unwrap(),
                references_columns: vec!["n".into()],
                on_delete: Default::default(),
                on_update: Default::default(),
            },
        );
        table
    }

    /// Issue #496, measured on SQL Server 17.0.4075.5: two tables in one
    /// schema declaring checks of one name cannot both be created, and a
    /// foreign key of that name collides with the check the same way.
    /// PostgreSQL 18.6 creates all three.
    #[test]
    fn two_tables_constraints_of_one_name_collide_only_where_constraints_share_the_namespace() {
        let schema = schema_of(&[
            ("coll.t1", with_check(table(), "c")),
            ("coll.t2", with_check(table(), "c")),
            ("coll.t3", with_foreign_key(table(), "c")),
        ]);
        let problems = check_constraint_names(&schema, &MinimalDialect);
        assert_eq!(problems.len(), 2, "{problems:?}");
        assert!(
            problems[0].contains("check constraint `coll.t1.c`")
                && problems[0].contains("check constraint `coll.t2.c`"),
            "{problems:?}"
        );
        assert!(
            problems[1].contains("foreign key `coll.t3.c`"),
            "{problems:?}"
        );
        assert!(
            check_constraint_names(&schema, &OverloadingDialect).is_empty(),
            "a check or foreign-key name is per table on PostgreSQL"
        );
    }

    /// The same namespace holds the tables, so a constraint named after
    /// another table, or after its own, collides with it (#496).
    #[test]
    fn a_constraint_named_after_a_table_collides_where_constraints_share_the_namespace() {
        let schema = schema_of(&[
            ("coll.t1", table()),
            ("coll.t2", with_primary_key(table(), "t1")),
            ("coll.t3", with_unique(table(), "t3")),
        ]);
        let problems = check_constraint_names(&schema, &MinimalDialect);
        assert_eq!(problems.len(), 2, "{problems:?}");
        assert!(
            problems
                .iter()
                .any(|p| p.contains("table `coll.t1`") && p.contains("primary key `coll.t2.t1`")),
            "{problems:?}"
        );
        assert!(
            problems
                .iter()
                .any(|p| p.contains("table `coll.t3`")
                    && p.contains("unique constraint `coll.t3.t3`")),
            "{problems:?}"
        );
    }

    /// The negative cases: another schema is another namespace, an index is
    /// not in it (measured: `CREATE INDEX c` beside a check `c` is accepted),
    /// and two constraints of one table are the table-local rule's to report,
    /// once (#179, #498).
    #[test]
    fn constraint_names_in_other_schemas_indexes_and_one_tables_own_are_not_this_rules() {
        let schema = schema_of(&[
            ("coll.t1", with_check(table(), "c")),
            ("other.t2", with_check(table(), "c")),
            ("coll.t3", with_index(table(), "c")),
            ("coll.t4", with_unique(with_check(table(), "k"), "k")),
        ]);
        assert!(
            check_constraint_names(&schema, &MinimalDialect).is_empty(),
            "{:?}",
            check_constraint_names(&schema, &MinimalDialect)
        );
    }

    /// Two tables in one schema declaring an index of the same name is the
    /// finding measured on PostgreSQL 18.6 in issue #176: the second
    /// `CREATE INDEX ix_n` fails with `42P07`. SQL Server keeps an index name
    /// unique per table, so the same declaration is valid there.
    #[test]
    fn two_tables_with_one_index_name_collide_only_where_indexes_share_the_namespace() {
        let schema = schema_of(&[
            ("coll.t1", with_index(table(), "ix_n")),
            ("coll.t2", with_index(table(), "ix_n")),
        ]);
        let problems = check_index_names(&schema, &OverloadingDialect);
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(problems[0].contains("coll.t1.ix_n"), "{problems:?}");
        assert!(problems[0].contains("coll.t2.ix_n"), "{problems:?}");
        assert!(problems[0].contains("coll.ix_n"), "{problems:?}");

        assert!(
            check_index_names(&schema, &MinimalDialect).is_empty(),
            "an index name is only unique per table on SQL Server"
        );
    }

    fn with_serial(mut table: Table, column: &str, name: Option<&str>) -> Table {
        let mut spec = pbps_model::Column::new("integer".parse().unwrap()).not_null();
        spec.value_source = pbps_model::ValueSource::Sequence(pbps_model::OwnedSequence {
            start: 1,
            increment: 1,
            name: name.map(str::to_owned),
            options: Default::default(),
        });
        table.columns.insert(column.into(), spec);
        table
    }

    #[test]
    fn declared_serial_sequence_names_are_unique_per_schema_and_name_both_columns() {
        for schema in [
            schema_of(&[(
                "app.t",
                with_serial(with_serial(table(), "a", Some("s")), "b", Some("s")),
            )]),
            schema_of(&[
                ("app.t", with_serial(table(), "a", Some("s"))),
                ("app.u", with_serial(table(), "b", Some("s"))),
            ]),
        ] {
            let found = check_index_names(&schema, &OverloadingDialect);
            assert_eq!(found.len(), 1, "{found:?}");
            assert!(found[0].contains("`serial` column `app.t.a`"), "{found:?}");
            assert_eq!(
                check_fixed_sequence_names(&schema, &OverloadingDialect),
                found
            );
            assert!(
                found[0].contains("`app.t.b`") || found[0].contains("`app.u.b`"),
                "{found:?}"
            );
            assert!(found[0].contains("both named `app.s`"), "{found:?}");
        }
        for (other_schema, other_name) in [("other", Some("s")), ("app", Some("S")), ("app", None)]
        {
            let schema = schema_of(&[
                ("app.t", with_serial(table(), "a", Some("s"))),
                (
                    &format!("{other_schema}.u"),
                    with_serial(table(), "b", other_name),
                ),
            ]);
            let found = check_index_names(&schema, &OverloadingDialect);
            assert!(found.is_empty(), "{found:?}");
        }
    }

    #[test]
    fn declared_serial_sequence_names_collide_with_each_declared_relation_kind() {
        for (other, descriptor) in [
            (schema_of(&[("app.s", table())]), "table `app.s`"),
            (
                schema_with(&[("app.s", ModuleKind::View)], &[]),
                "view `app.s`",
            ),
            (
                schema_of(&[("app.u", with_index(table(), "s"))]),
                "index `app.u.s`",
            ),
            (
                schema_of(&[("app.u", with_primary_key(table(), "s"))]),
                "primary key `app.u.s`",
            ),
            (
                schema_of(&[("app.u", with_unique(table(), "s"))]),
                "unique constraint `app.u.s`",
            ),
        ] {
            let mut schema = other;
            schema.tables.insert(
                "app.t".parse().unwrap(),
                with_serial(table(), "n", Some("s")),
            );
            let found = check_index_names(&schema, &OverloadingDialect);
            assert_eq!(found.len(), 1, "{found:?}");
            assert!(found[0].contains(descriptor), "{found:?}");
            assert!(found[0].contains("`serial` column `app.t.n`"), "{found:?}");
            assert_eq!(
                check_fixed_sequence_names(&schema, &OverloadingDialect),
                found
            );
        }
        // Checks have no backing relation, and an omitted sequence name is unknown.
        let schema = schema_of(&[
            ("app.t", with_serial(table(), "n", Some("s"))),
            ("app.u", with_check(table(), "s")),
        ]);
        assert!(check_index_names(&schema, &OverloadingDialect).is_empty());
        let schema = schema_of(&[
            ("app.t", with_serial(table(), "n", None)),
            ("app.t_n_seq", table()),
        ]);
        assert!(check_index_names(&schema, &OverloadingDialect).is_empty());
    }

    #[test]
    fn diagnostic_serial_sequence_claims_keep_rejected_column_sources() {
        let schema = schema_of(&[
            ("app.t", with_serial(table(), "a", Some("s"))),
            ("app.u", with_serial(table(), "b", None)),
        ]);
        let sequence = schema.tables[&"app.t".parse().unwrap()].columns["a"]
            .value_source
            .clone();
        let conflicts = [(
            "app.u".parse().unwrap(),
            [(
                "b".into(),
                vec![pbps_model::ValueSource::Default("0".into()), sequence],
            )]
            .into(),
        )]
        .into();
        let found = check_index_names_with_sources(&schema, &OverloadingDialect, &conflicts);
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(
            found[0].contains("`app.t.a`") && found[0].contains("`app.u.b`"),
            "{found:?}"
        );
        assert!(check_index_names(&schema, &OverloadingDialect).is_empty());
    }

    #[test]
    fn fixed_sequence_checks_exclude_other_collisions_and_share_each_refusal_once() {
        let mut schema = schema_of(&[
            (
                "app.t",
                with_serial(with_index(table(), "ix_n"), "n", Some("s")),
            ),
            ("app.u", with_index(table(), "ix_n")),
        ]);
        // An unrelated fixed sequence does not bring ordinary index conflicts
        // into the offline plan's narrower gate.
        assert_eq!(check_index_names(&schema, &OverloadingDialect).len(), 1);
        assert!(check_fixed_sequence_names(&schema, &OverloadingDialect).is_empty());

        schema.tables.insert("app.s".parse().unwrap(), table());
        let fixed = check_fixed_sequence_names(&schema, &OverloadingDialect);
        assert_eq!(fixed.len(), 1, "{fixed:?}");
        let all = check_index_names(&schema, &OverloadingDialect);
        assert_eq!(all.len(), 2, "{all:?}");
        assert_eq!(
            all.iter().filter(|problem| **problem == fixed[0]).count(),
            1
        );
        assert!(check_fixed_sequence_names(&schema, &MinimalDialect).is_empty());
    }

    /// An index named after a table in the same schema is the same namespace
    /// collision from the other direction (issue #176).
    #[test]
    fn an_index_named_after_a_table_collides_where_indexes_share_the_namespace() {
        let schema = schema_of(&[("coll.t1", table()), ("coll.t2", with_index(table(), "t1"))]);
        let problems = check_index_names(&schema, &OverloadingDialect);
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(problems[0].contains("table `coll.t1`"), "{problems:?}");
        assert!(problems[0].contains("index `coll.t2.t1`"), "{problems:?}");

        assert!(check_index_names(&schema, &MinimalDialect).is_empty());
    }

    /// A standalone sequence is in the relation namespace with tables, views, indexes and the
    /// indexes behind named keys (#2721): the same rule that compares those with each other
    /// compares it, and says so with the same message shape. The same name in another schema
    /// is no collision, and an engine that keeps no such namespace is not asked.
    #[test]
    fn a_standalone_sequence_collides_with_every_other_relation_of_its_name() {
        let sequence = |name: &str| {
            (
                name.parse::<ObjectName>().unwrap(),
                pbps_model::Sequence {
                    ty: ColumnType::simple("bigint"),
                    start: 1,
                    increment: 1,
                    options: Default::default(),
                },
            )
        };
        let with_sequence = |mut schema: Schema, name: &str| {
            let (key, value) = sequence(name);
            schema.sequences.insert(key, value);
            schema
        };
        let found = |schema: &Schema| check_index_names(schema, &OverloadingDialect);

        let same_table = with_sequence(schema_of(&[("coll.foo", table())]), "coll.foo");
        let problems = found(&same_table);
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(
            problems[0].contains("table `coll.foo`")
                && problems[0].contains("sequence `coll.foo`")
                && problems[0].contains("are both named `coll.foo`")
                && problems[0].contains("one namespace per schema"),
            "{problems:?}"
        );
        let index = with_sequence(
            schema_of(&[("coll.t", with_index(table(), "foo"))]),
            "coll.foo",
        );
        let problems = found(&index);
        assert!(
            problems.len() == 1
                && problems[0].contains("sequence `coll.foo`")
                && problems[0].contains("index `coll.t.foo`"),
            "{problems:?}"
        );
        let key = with_sequence(
            schema_of(&[("coll.t", with_primary_key(table(), "foo"))]),
            "coll.foo",
        );
        assert!(
            found(&key).iter().any(
                |p| p.contains("sequence `coll.foo`") && p.contains("primary key `coll.t.foo`")
            ),
            "{:?}",
            found(&key)
        );
        let unique = with_sequence(
            schema_of(&[("coll.t", with_unique(table(), "foo"))]),
            "coll.foo",
        );
        assert!(
            found(&unique)
                .iter()
                .any(|p| p.contains("unique constraint `coll.t.foo`")),
            "{:?}",
            found(&unique)
        );
        // Two sequences cannot share a name: they are one map key. Negatives: another schema,
        // another name, and an engine without the shared namespace.
        let elsewhere = with_sequence(schema_of(&[("coll.foo", table())]), "other.foo");
        assert!(found(&elsewhere).is_empty(), "{:?}", found(&elsewhere));
        let renamed = with_sequence(schema_of(&[("coll.foo", table())]), "coll.bar");
        assert!(found(&renamed).is_empty());
        assert!(check_index_names(&same_table, &MinimalDialect).is_empty());
    }

    /// A named unique constraint is backed by an index of that name (the
    /// review-widened half of issue #176), so it collides with a declared
    /// index sharing its name.
    #[test]
    fn a_unique_constraint_and_an_index_sharing_a_name_collide() {
        let schema = schema_of(&[
            ("coll.t1", with_unique(table(), "uq_n")),
            ("coll.t2", with_index(table(), "uq_n")),
        ]);
        let problems = check_index_names(&schema, &OverloadingDialect);
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(
            problems[0].contains("unique constraint `coll.t1.uq_n`"),
            "{problems:?}"
        );
        assert!(problems[0].contains("index `coll.t2.uq_n`"), "{problems:?}");

        assert!(check_index_names(&schema, &MinimalDialect).is_empty());
    }

    /// A named primary key is backed by an index too, and a unique constraint
    /// named after a table collides with it from the other direction — both
    /// measured on 18.6 in the widened issue.
    #[test]
    fn a_primary_key_and_a_unique_constraint_named_after_a_table_collide() {
        let pk_schema = schema_of(&[
            ("coll.t1", with_primary_key(table(), "ix_n")),
            ("coll.t2", with_index(table(), "ix_n")),
        ]);
        let problems = check_index_names(&pk_schema, &OverloadingDialect);
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(
            problems[0].contains("primary key `coll.t1.ix_n`"),
            "{problems:?}"
        );
        assert!(problems[0].contains("index `coll.t2.ix_n`"), "{problems:?}");
        assert!(check_index_names(&pk_schema, &MinimalDialect).is_empty());

        let uq_schema = schema_of(&[
            ("coll.t1", with_unique(table(), "t2")),
            ("coll.t2", table()),
        ]);
        let problems = check_index_names(&uq_schema, &OverloadingDialect);
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(problems[0].contains("table `coll.t2`"), "{problems:?}");
        assert!(
            problems[0].contains("unique constraint `coll.t1.t2`"),
            "{problems:?}"
        );
        assert!(check_index_names(&uq_schema, &MinimalDialect).is_empty());
    }

    /// The boundary, measured beside the collisions above: a check constraint
    /// has no backing index, so it is not in this namespace at all, even when
    /// it is named after a table. This is the negative case issue #176 names
    /// explicitly.
    #[test]
    fn a_check_constraint_named_after_a_table_is_not_a_collision() {
        let schema = schema_of(&[("coll.t1", with_check(table(), "t2")), ("coll.t2", table())]);
        assert!(
            check_index_names(&schema, &OverloadingDialect).is_empty(),
            "{:?}",
            check_index_names(&schema, &OverloadingDialect)
        );
        assert!(check_index_names(&schema, &MinimalDialect).is_empty());
    }

    /// A view is in `pg_class` beside tables, so an index named after one
    /// collides too — the same boundary `shares_namespace_with_tables`
    /// already draws for a module against a table.
    #[test]
    fn an_index_named_after_a_view_collides_where_views_share_the_namespace() {
        let mut schema = schema_of(&[("coll.t1", with_index(table(), "v"))]);
        schema
            .modules
            .insert("coll.v".parse().unwrap(), module(ModuleKind::View));
        let problems = check_index_names(&schema, &OverloadingDialect);
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(problems[0].contains("view `coll.v`"), "{problems:?}");
        assert!(problems[0].contains("index `coll.t1.v`"), "{problems:?}");
    }

    /// One defect, one finding. A named primary key and a unique constraint on
    /// the same table sharing a name is refused by
    /// `Table::constraint_name_conflicts`, which every dialect's
    /// `validate_table` runs, so reporting it here as well gave the same
    /// declaration two findings — on `validate`, and again on the connected
    /// planning and bootstrap gates that run the same list (issue #498,
    /// DECISIONS 141).
    ///
    /// The table-local rule keeps it because it is the narrower and the
    /// engine-independent one: it holds on SQL Server, where this function does
    /// not run at all.
    #[test]
    fn a_primary_key_and_a_unique_constraint_of_one_table_are_left_to_the_table_local_rule() {
        let shared = with_unique(with_primary_key(table(), "shared"), "shared");
        assert_eq!(
            shared.constraint_name_conflicts().len(),
            1,
            "the premise: the table-local rule refuses this declaration"
        );
        let schema = schema_of(&[("coll.t1", shared)]);
        assert!(
            check_index_names(&schema, &OverloadingDialect).is_empty(),
            "{:?}",
            check_index_names(&schema, &OverloadingDialect)
        );
        assert!(check_index_names(&schema, &MinimalDialect).is_empty());
    }

    /// And nothing else moves. Each of these is a collision no table-local
    /// rule can see — across two tables, or against an index, which
    /// `constraint_name_conflicts` deliberately excludes — so each is still
    /// this function's to report.
    #[test]
    fn the_collisions_no_table_local_rule_can_see_are_still_reported() {
        for (label, tables) in [
            (
                "two tables' key constraints",
                vec![
                    ("coll.t1", with_primary_key(table(), "shared")),
                    ("coll.t2", with_unique(table(), "shared")),
                ],
            ),
            (
                "a primary key and an index on one table",
                vec![(
                    "coll.t1",
                    with_index(with_primary_key(table(), "shared"), "shared"),
                )],
            ),
            (
                "a unique constraint and an index on one table",
                vec![(
                    "coll.t1",
                    with_index(with_unique(table(), "shared"), "shared"),
                )],
            ),
            (
                "a primary key named after a table",
                vec![
                    ("coll.t1", with_primary_key(table(), "t2")),
                    ("coll.t2", table()),
                ],
            ),
        ] {
            let schema = schema_of(&tables);
            let problems = check_index_names(&schema, &OverloadingDialect);
            assert_eq!(problems.len(), 1, "{label}: {problems:?}");
            assert!(
                problems[0].contains("shared") || problems[0].contains("t2"),
                "{label}"
            );
        }
    }

    /// The three constraint kinds the table-local rule owns outright: none of
    /// them is backed by an index, so a name they share was never this
    /// function's to report and is unaffected by the deduplication above.
    #[test]
    fn a_check_or_foreign_key_sharing_a_name_stays_with_the_table_local_rule() {
        let shared = with_check(with_primary_key(table(), "shared"), "shared");
        assert_eq!(shared.constraint_name_conflicts().len(), 1);
        let schema = schema_of(&[("coll.t1", shared)]);
        assert!(
            check_index_names(&schema, &OverloadingDialect).is_empty(),
            "{:?}",
            check_index_names(&schema, &OverloadingDialect)
        );
    }
}

/// The three statements that frame a transaction in a dialect
/// ([`Dialect::transaction_framing`]).
///
/// `pbps-db` owns *when* a transaction opens and closes and what a failure on
/// the way out must not hide; how each step is spelled is the dialect's. Three
/// plain strings rather than a trait, because nothing about the framing varies
/// between engines except the text. `Cow` because one of them can carry the
/// target's time zone, known only at run time (DEC-1916.1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransactionFraming {
    /// Opens the transaction — and, where the engine needs telling, makes any
    /// statement error doom it.
    pub begin: Cow<'static, str>,
    /// Commits it.
    pub commit: Cow<'static, str>,
    /// Rolls it back. Must succeed on a transaction the server has already
    /// aborted, or the rollback's own error replaces the statement that broke.
    pub rollback: Cow<'static, str>,
}

/// The minimal dialect used by tests and by Phase 1.
///
/// **It is not any real database.** It implements only the conservative rules
/// needed for type comparison, so that database-independent logic (diff, risk
/// classification) can be tested. The real MSSQL implementation lands in Phase 2.
///
/// Conservative means: when in doubt, call it dangerous. Better to make the user
/// approve one more time than to let a truncating change through unflagged.
#[derive(Debug, Clone, Copy, Default)]
pub struct MinimalDialect;

impl Dialect for MinimalDialect {
    fn name(&self) -> &'static str {
        "minimal"
    }

    /// Standard SQL, for the same reason as the transaction framing below: a
    /// dialect that is not any real database may not claim one's brackets.
    fn lexicon(&self) -> Lexicon {
        Lexicon::ANSI
    }

    /// Standard SQL, which is all a dialect that is not any real database can
    /// honestly say. Nothing opens a connection with this dialect.
    fn transaction_framing(&self, _zone: &SessionZone) -> TransactionFraming {
        TransactionFraming {
            begin: "START TRANSACTION;".into(),
            commit: "COMMIT;".into(),
            rollback: "ROLLBACK;".into(),
        }
    }

    /// None: nothing opens a connection with this dialect, so nothing probes
    /// through it.
    fn probe_framing(&self) -> Option<TransactionFraming> {
        None
    }

    /// No alias expansion — which names alias which is real-dialect knowledge.
    fn normalize_type(&self, ty: &ColumnType) -> Result<ColumnType, DialectError> {
        Ok(ty.clone())
    }

    fn type_change_risk(&self, from: &ColumnType, to: &ColumnType) -> TypeChangeRisk {
        if from == to {
            return TypeChangeRisk::Safe;
        }
        if from.base != to.base {
            return TypeChangeRisk::Incompatible;
        }
        match (from.is_max(), to.is_max()) {
            // Shrinking from unbounded to bounded can always truncate.
            (true, false) => TypeChangeRisk::Narrowing,
            // Widening to unbounded is safe.
            (false, true) => TypeChangeRisk::Safe,
            _ => match (from.first_int_arg(), to.first_int_arg()) {
                (Some(a), Some(b)) if b < a => TypeChangeRisk::Narrowing,
                (Some(_), Some(_)) => TypeChangeRisk::Safe,
                // A mismatch in whether arguments are present at all (say
                // decimal → decimal(18,2)) is ambiguous; conservatively treat it
                // as narrowing.
                _ => TypeChangeRisk::Narrowing,
            },
        }
    }

    fn fold_ident<'a>(&self, ident: &'a str) -> Cow<'a, str> {
        Cow::Borrowed(ident)
    }

    fn quote_ident(&self, ident: &str) -> Result<String, DialectError> {
        if ident.contains('"') {
            return Err(DialectError::UnquotableIdent(ident.to_owned()));
        }
        Ok(format!("\"{ident}\""))
    }

    fn validate_table(&self, _name: &TableName, _table: &Table) -> Vec<DialectError> {
        Vec::new()
    }

    fn intermediate_tables(
        &self,
        _change: &Change,
        _strategy: Strategy,
    ) -> Result<Vec<TableName>, DialectError> {
        Err(DialectError::Unsupported {
            dialect: "minimal",
            feature: "SQL generation (the real emitter arrives in Phase 2)".to_owned(),
        })
    }

    // Answers that say "none" or give a constant, each written out so that it
    // is this dialect's own answer and not one it inherits (#3444, DEC-3444.2).
    fn implied_grants(&self, _schema: &mut Schema) {}
    fn retype_dependents(&self, _from: &ColumnType, _to: &ColumnType) -> RetypeDependents {
        RetypeDependents::default()
    }
    fn enum_rebuild_dependents(&self) -> RetypeDependents {
        RetypeDependents::default()
    }
    fn recollate_dependents(&self) -> RetypeDependents {
        RetypeDependents::default()
    }
    fn nullability_dependents(&self, _to_nullable: bool) -> RetypeDependents {
        RetypeDependents::default()
    }
    fn foreign_key_types_compatible(
        &self,
        _referencing: &ColumnType,
        _referenced: &ColumnType,
    ) -> Option<bool> {
        None
    }
    fn holds_descriptions(&self) -> bool {
        false
    }
    fn records_conversions(&self) -> bool {
        false
    }
    fn type_change_needs_using(&self, _from: &ColumnType, _to: &ColumnType) -> bool {
        false
    }
    fn collation_change_risk(&self, _to: &ColumnType) -> Option<RiskClass> {
        None
    }
    fn generated_table_parts(
        &self,
        _change: &Change,
        _ids: &pbps_model::IdsFile,
        _functions: &[pbps_model::ModuleId],
        _needs_complete_shape: bool,
    ) -> Result<Option<Vec<Change>>, DialectError> {
        Ok(None)
    }
    fn creation_inline(
        &self,
        _name: &pbps_model::TableName,
        _table: &pbps_model::Table,
    ) -> creation::Inline {
        creation::Inline::default()
    }
    fn scratch_text_edges_are_guesses(&self) -> bool {
        false
    }
    fn generation_column_names(
        &self,
        _text: &str,
        _table: &pbps_model::TableName,
    ) -> Option<std::collections::BTreeSet<String>> {
        None
    }
    fn generation_table_name_only(&self, _text: &str, _table: &pbps_model::TableName) -> bool {
        false
    }
    fn validate_module(&self, _id: &ModuleId, _module: &Module) -> Vec<DialectError> {
        Vec::new()
    }
    fn trigger_table_is_in_text(&self) -> bool {
        true
    }
    fn shares_namespace_with_tables(&self, _kind: ModuleKind) -> bool {
        true
    }
    fn trigger_names_are_database_wide(&self) -> bool {
        false
    }
    fn overloads(&self, _kind: ModuleKind) -> bool {
        false
    }
    fn relations_have_row_types(&self) -> bool {
        false
    }
    fn indexes_share_namespace_with_tables(&self) -> bool {
        false
    }
    fn constraints_share_namespace_with_tables(&self) -> bool {
        true
    }
    fn keys_claim_index_name(&self) -> bool {
        true
    }
    fn partition_copy_retry<'n>(&self, _name: &'n str) -> Option<(&'n str, usize)> {
        None
    }
    fn partition_copy_names(
        &self,
        _leaf: &TableName,
        _copy: &PartitionCopy<'_>,
        _asked: &BTreeMap<&str, BTreeSet<usize>>,
    ) -> Vec<String> {
        Vec::new()
    }
    fn generated_constraint_names(
        &self,
        _name: &TableName,
        _table: &Table,
    ) -> Vec<pbps_model::ObjectLocalName> {
        Vec::new()
    }
    fn implicit_relation_names(&self, _name: &TableName, _table: &Table) -> Vec<ImplicitRelation> {
        Vec::new()
    }
    fn unnamed_primary_key_name(&self, _table: &TableName) -> Option<String> {
        None
    }
    fn unnamed_default_class(
        &self,
        _method: pbps_model::IndexMethod,
        _declared: &[&pbps_model::IndexColumn],
        _stored: &[&pbps_model::IndexColumn],
    ) -> Vec<UnnamedDefaultClass> {
        Vec::new()
    }
    fn identity_sequence_name(&self, _table: &TableName, _column: &str) -> Option<String> {
        None
    }
    fn companion_type_names(&self, _name: &pbps_model::ObjectName) -> Vec<pbps_model::ObjectName> {
        Vec::new()
    }
    fn declares_a_constraint(&self, _module: &Module) -> bool {
        false
    }
    fn clones_to_partitions(&self, _trigger: &Module) -> bool {
        false
    }
    fn implicit_relation_fallbacks(
        &self,
        _name: &TableName,
        _table: &Table,
        _suffix: u32,
    ) -> Vec<String> {
        Vec::new()
    }
    fn bare_name_rank(&self, _from: &str, _to: &str) -> Option<usize> {
        Some(0)
    }
    fn rebound_modules(
        &self,
        _declared: &Schema,
        _arriving: &[ModuleId],
        _already_changed: &BTreeSet<ModuleId>,
    ) -> BTreeSet<ModuleId> {
        BTreeSet::new()
    }
    fn schema_bound_teardown(
        &self,
        _base: &Schema,
        _declared: &Schema,
        _changes: &[Change],
    ) -> BTreeSet<ModuleId> {
        BTreeSet::new()
    }
    fn stale_names(
        &self,
        _base: &Schema,
        _declared: &Schema,
        _changes: &[Change],
    ) -> Result<Vec<StaleName>, String> {
        Ok(Vec::new())
    }
    fn ungates_a_restated_trigger(&self) -> bool {
        false
    }
    fn manages_roles(&self) -> bool {
        true
    }
    fn changes_numbering(&self) -> bool {
        false
    }
    fn refuses_dropping_last_column(&self) -> bool {
        false
    }
    fn module_edit(&self) -> pbps_model::ModuleEdit {
        pbps_model::ModuleEdit::Replace
    }
    fn replaces_proven_modules(&self, _kind: pbps_model::ModuleKind) -> bool {
        false
    }
    fn alters_modules_in_place(&self, _kind: pbps_model::ModuleKind) -> bool {
        false
    }
    fn rebuilds_tables(&self) -> bool {
        false
    }
    fn needs_table_rebuild(&self, _change: &Change) -> bool {
        false
    }
    fn retype_stored(
        &self,
        _stored: &str,
        _retypes: &[pbps_model::StoredRetype],
    ) -> Option<String> {
        None
    }
    fn rowid_column<'t>(&self, _table: &'t Table) -> Option<&'t pbps_model::ColumnName> {
        None
    }
    fn rebuild_performs(&self, _change: &Change) -> bool {
        false
    }
    fn rebuild_heads(&self, changes: &[pbps_model::PlannedChange]) -> Vec<Option<usize>> {
        vec![None; changes.len()]
    }
    fn binds_foreign_keys_to_an_index(&self) -> bool {
        true
    }
    fn has_extensions(&self) -> bool {
        false
    }
    fn manages_row_security(&self) -> bool {
        false
    }
    fn puts_checks_back_unvalidated(&self) -> bool {
        false
    }
    fn has_cross_database_dependencies(&self) -> bool {
        false
    }
    fn names_relations_in_literals(&self) -> bool {
        false
    }
    fn filter_binds_expression(&self) -> bool {
        true
    }
    fn resolved_by_name(&self, _node: &str, _path: &[String]) -> bool {
        true
    }
    fn compares_names_exactly(&self) -> bool {
        false
    }
    fn engine_effects(
        &self,
        _op: &pbps_model::operation::Operation,
        _owners: &dyn pbps_model::operation::Owners,
        _before: pbps_model::operation::Snapshot<'_>,
        _after: pbps_model::operation::Snapshot<'_>,
        _catalog: Option<&slots::CatalogFacts>,
        _captured: &pbps_model::operation::Captured,
    ) -> Result<pbps_model::operation::Effects, pbps_model::operation::OwnerError> {
        Ok(pbps_model::operation::Effects::default())
    }
    fn expression_reads(
        &self,
        _op: &pbps_model::operation::Operation,
        _owners: &dyn pbps_model::operation::Owners,
    ) -> Result<Vec<pbps_model::operation::Named>, pbps_model::operation::OwnerError> {
        Ok(Vec::new())
    }
    fn symbolic_effects(
        &self,
        _op: &pbps_model::operation::Operation,
        _owners: &dyn pbps_model::operation::Owners,
        _before: pbps_model::operation::Snapshot<'_>,
        _after: pbps_model::operation::Snapshot<'_>,
        _facts: &pbps_model::operation::symbolic::Facts,
        _lineage: &pbps_model::operation::Lineage,
    ) -> Result<pbps_model::operation::Effects, pbps_model::operation::OwnerError> {
        Ok(Default::default())
    }
    fn symbolic_facts(
        &self,
        _before: pbps_model::operation::Snapshot<'_>,
        _after: pbps_model::operation::Snapshot<'_>,
        _stored: &pbps_model::operation::MembershipCatalog,
    ) -> pbps_model::operation::symbolic::Facts {
        Default::default()
    }
    fn creates_public_executable_routines(&self) -> bool {
        false
    }
    fn validate_role(
        &self,
        _name: &pbps_model::RoleName,
        _role: &Role,
        _schema: &Schema,
    ) -> Vec<DialectError> {
        Vec::new()
    }
    fn validate_partition(
        &self,
        _name: &TableName,
        _partition: &Table,
        _parent: &Table,
    ) -> Vec<DialectError> {
        Vec::new()
    }
    fn intermediate_types(
        &self,
        _change: &Change,
        _strategy: Strategy,
    ) -> Result<Vec<pbps_model::TypeRef>, DialectError> {
        Ok(Vec::new())
    }
    fn preflight(&self, _names: &pbps_model::plan_names::PlanNames<'_>) -> Preflight {
        Preflight::default()
    }
    fn partition_meetings(&self) -> bool {
        false
    }
    fn batch_separator(&self) -> Option<&'static str> {
        None
    }
    fn session_pins(&self, _zone: &SessionZone) -> Option<String> {
        None
    }
    fn reads_back_at_default(&self, _column: &pbps_model::Column) -> bool {
        false
    }
    fn declaration_notes(&self, _schema: &Schema) -> Vec<String> {
        Vec::new()
    }
    fn deprecated_types(&self) -> &'static [(&'static str, &'static str)] {
        &[]
    }
}

/// [`MinimalDialect`] for an engine that holds descriptions as comments (#2729): the same
/// rules, with the one capability a test of the comment planning needs. Not any real database
/// either.
#[derive(Debug, Clone, Copy, Default)]
pub struct DescribingDialect;

impl Dialect for DescribingDialect {
    fn probe_framing(&self) -> Option<TransactionFraming> {
        None
    }

    fn fold_ident<'a>(&self, ident: &'a str) -> Cow<'a, str> {
        Cow::Borrowed(ident)
    }

    fn holds_descriptions(&self) -> bool {
        true
    }

    crate::answers_of!(
        MinimalDialect =>
        name, normalize_type, type_change_risk, quote_ident, lexicon, validate_table,
        intermediate_tables, transaction_framing, implied_grants, retype_dependents,
        enum_rebuild_dependents, recollate_dependents, nullability_dependents,
        foreign_key_types_compatible, records_conversions, type_change_needs_using,
        collation_change_risk, generated_table_parts, creation_inline,
        scratch_text_edges_are_guesses, generation_column_names, generation_table_name_only,
        validate_module, trigger_table_is_in_text, shares_namespace_with_tables,
        trigger_names_are_database_wide, overloads, relations_have_row_types,
        indexes_share_namespace_with_tables, constraints_share_namespace_with_tables,
        keys_claim_index_name, generated_constraint_names, implicit_relation_names,
        unnamed_primary_key_name, identity_sequence_name, companion_type_names,
        declares_a_constraint, clones_to_partitions, implicit_relation_fallbacks, bare_name_rank,
        rebound_modules, schema_bound_teardown, stale_names, ungates_a_restated_trigger,
        manages_roles, changes_numbering, refuses_dropping_last_column, module_edit,
        alters_modules_in_place, rebuilds_tables, needs_table_rebuild, rebuild_performs, rebuild_heads,
        binds_foreign_keys_to_an_index, has_extensions, manages_row_security, puts_checks_back_unvalidated,
        has_cross_database_dependencies, names_relations_in_literals, filter_binds_expression,
        compares_names_exactly, engine_effects, expression_reads, symbolic_effects, symbolic_facts,
        creates_public_executable_routines, validate_role, validate_partition, intermediate_types,
        preflight, partition_meetings, batch_separator, session_pins, reads_back_at_default,
        declaration_notes, deprecated_types,
        partition_copy_retry, partition_copy_names, unnamed_default_class, replaces_proven_modules,
        retype_stored, rowid_column, resolved_by_name,
    );
}

#[cfg(test)]
mod code_only_tests {
    use super::*;

    const PG: Lexicon = Lexicon {
        whitespace_is_ascii: true,
        quoted_identifiers: &[('"', '"')],
        escape_strings: true,
        dollar_quoted_strings: true,
        string_prefixes: &["u&", "e", "n", "b", "x"],
        identifier_continues: continues_ident,
        reserved: never_reserved,
        unicode_identifiers: true,
    };
    #[test]
    fn routine_language_comes_from_the_header_including_quoted_spellings() {
        for language in ["plpgsql", "\"plpgsql\"", "'plpgsql'", "E'plpgsql'"] {
            let definition =
                format!("() RETURNS integer LANGUAGE {language} AS $$ BEGIN RETURN 1; END $$");
            assert_eq!(PG.routine_language(&definition).as_deref(), Some("plpgsql"));
        }
        assert_eq!(PG.routine_language("(language integer DEFAULT 1) RETURNS integer LANGUAGE SQL AS $$ SELECT 1 /* LANGUAGE plpgsql */ $$").as_deref(), Some("sql"));
        assert_eq!(
            PG.routine_language("() RETURNS text AS $$ LANGUAGE plpgsql $$"),
            None
        );
        assert_eq!(
            PG.routine_language("() RETURNS text /* LANGUAGE plpgsql */ AS 'x'"),
            None
        );
    }

    #[test]
    fn routine_body_range_excludes_defaults_and_clauses_after_the_body() {
        for body in [
            "$$ BEGIN RETURN 'new'; END $$",
            "$body$ BEGIN RETURN 'new'; END $body$",
            "'BEGIN RETURN ''new''; END'",
            "E'BEGIN RETURN \\'new\\'; END'",
            "U&'BEGIN RETURN ''new''; END'",
        ] {
            let definition = format!(
                "(\"as\" text DEFAULT 'old', x text = $$AS 'fake'$$) RETURNS text \
                 /* AS 'fake' */ AS /* body */ {body} LANGUAGE plpgsql \
                 SET application_name TO 'after'"
            );
            let range = PG.routine_body(&definition).unwrap();
            assert_eq!(&definition[range.clone()], body);
            assert_eq!(
                PG.string_literals(&definition[..range.start]),
                ["old", "AS 'fake'"]
            );
            assert_eq!(PG.string_literals(&definition[range.end..]), ["after"]);
            assert_eq!(PG.routine_language(&definition).as_deref(), Some("plpgsql"));
        }
        for definition in [
            "(x text DEFAULT 'AS') RETURNS text LANGUAGE sql BEGIN ATOMIC SELECT x; END",
            "() RETURNS text LANGUAGE plpgsql /* AS 'fake' */",
            "() RETURNS text LANGUAGE plpgsql AS missing",
            "() RETURNS text LANGUAGE plpgsql AS $$unterminated",
        ] {
            assert_eq!(PG.routine_body(definition), None, "{definition}");
        }
    }

    const MSSQL: Lexicon = Lexicon {
        whitespace_is_ascii: false,
        quoted_identifiers: &[('[', ']'), ('"', '"')],
        escape_strings: false,
        dollar_quoted_strings: false,
        string_prefixes: &["n"],
        identifier_continues: pbps_model::module::is_regular_identifier_continue,
        reserved: never_reserved,
        unicode_identifiers: false,
    };

    /// `text` with each of `regions` replaced by spaces, character for
    /// character — what the blanking of exactly those regions looks like.
    fn blanked(text: &str, regions: &[&str]) -> String {
        regions.iter().fold(text.to_owned(), |out, region| {
            out.replace(region, &" ".repeat(region.chars().count()))
        })
    }

    /// Every character PostgreSQL separates tokens with, and no other.
    ///
    /// **Measured** on 18.6, one `ALTER TABLE … CHECK (<char>)` per character:
    /// the six ASCII separators are each `syntax error at or near ")"`, and
    /// every non-ASCII member of Unicode White_Space names a column instead
    /// (`column " " does not exist`). The vertical tab is the one Rust's
    /// `trim_ascii` leaves out, and the one that reached the engine as an
    /// empty `CHECK` (issue #480).
    #[test]
    fn only_the_six_ascii_separators_are_absent_expressions_on_postgres() {
        for ch in ['\u{20}', '\u{9}', '\u{a}', '\u{b}', '\u{c}', '\u{d}'] {
            assert_eq!(
                PG.expression_in(&ch.to_string()),
                Expression::Absent,
                "{ch:?} separates tokens on this engine"
            );
        }
        // The measured identifier half, which is why this is not a `trim`.
        for ch in [
            '\u{85}', '\u{a0}', '\u{1680}', '\u{2000}', '\u{2003}', '\u{2028}', '\u{2029}',
            '\u{202f}', '\u{205f}', '\u{3000}',
        ] {
            assert_eq!(
                PG.expression_in(&ch.to_string()),
                Expression::Present,
                "{ch:?} names a column on this engine"
            );
        }
        // Rust's own classes, for the record: `trim` would refuse the whole
        // second list, and `trim_ascii` accepts a vertical tab the engine
        // does not.
        assert!(!'\u{b}'.is_ascii_whitespace());
        assert!('\u{a0}'.is_whitespace());
        // Mixtures are still absent, and a mixture with an identifier is not.
        assert_eq!(PG.expression_in(" \t\u{b}\r\n\u{c}"), Expression::Absent);
        assert_eq!(PG.expression_in("\t\u{a0}\n"), Expression::Present);
        assert_eq!(PG.expression_in(""), Expression::Absent);
    }

    /// Comments are layout too, and they are not whitespace bytes.
    ///
    /// **Measured** on 18.6: a check constraint and a partial index's `WHERE`
    /// each answer `syntax error at or near ")"` for a line comment, a block
    /// comment, the nesting form, and any mixture of them with whitespace
    /// (issue #482).
    #[test]
    fn comments_are_absent_expressions_and_what_surrounds_them_is_not() {
        for text in [
            "-- nothing\n",
            "-- nothing",
            "/* nothing */",
            "/* a /* b */ c */",
            "  /* a */ \t\n -- b\n",
            "-- a\n-- b\n",
        ] {
            assert_eq!(PG.expression_in(text), Expression::Absent, "{text:?}");
        }
        for text in ["/* a */ true", "true /* a */", "true -- a\n", "-x", "a/b"] {
            assert_eq!(PG.expression_in(text), Expression::Present, "{text:?}");
        }
    }

    /// A literal and a quoted identifier are content, and the scan stops at
    /// the one that opens first — which is what keeps a `--` inside a literal
    /// from being read as a comment.
    ///
    /// **Measured** on 18.6, and this is the half that would refuse a valid
    /// declaration if it were wrong: `CHECK ('true')` and `CHECK ("flag")` are
    /// accepted outright, while `CHECK ('-- not a comment')` is refused on
    /// *type* grounds (`invalid input syntax for type boolean`) rather than as
    /// a missing expression.
    #[test]
    fn a_literal_or_a_quoted_name_is_an_expression_even_when_it_reads_like_a_comment() {
        for text in [
            "'true'",
            "\"flag\"",
            "'-- not a comment'",
            "'/* still data */'",
            "$q$ -- data $q$::boolean",
            "E'x'",
            "  '-- a'  ",
        ] {
            assert_eq!(PG.expression_in(text), Expression::Present, "{text:?}");
        }
    }

    /// Absent, empty and unreadable are three different things.
    ///
    /// **Measured** on 18.6, `CHECK (/* a)` is `unterminated /* comment`, not
    /// a syntax error about a missing expression — so this must not be called
    /// empty, and the engine keeps the sentence that names the real cause.
    #[test]
    fn text_that_ends_inside_a_block_comment_is_unreadable_rather_than_absent() {
        for text in ["/* a", "/* a /* b */", "  /* a */ /* b"] {
            assert_eq!(PG.expression_in(text), Expression::Unreadable, "{text:?}");
        }
        // The closed forms of the same shapes, for contrast.
        assert_eq!(PG.expression_in("/* a */"), Expression::Absent);
        assert_eq!(PG.expression_in("/* a /* b */ */"), Expression::Absent);
    }

    /// The other engine takes Unicode White_Space as a separator, so the same
    /// text is a different answer there (DECISIONS 475). One lexicon field,
    /// two answers — which is the whole reason this is asked of the lexicon.
    #[test]
    fn the_engines_disagree_about_non_ascii_layout_and_agree_about_comments() {
        assert_eq!(MSSQL.expression_in("\u{a0}"), Expression::Absent);
        assert_eq!(PG.expression_in("\u{a0}"), Expression::Present);
        for lexicon in [PG, MSSQL] {
            assert_eq!(lexicon.expression_in("/* a */"), Expression::Absent);
            assert_eq!(lexicon.expression_in("-- a\n"), Expression::Absent);
            assert_eq!(lexicon.expression_in("x > 0"), Expression::Present);
        }
    }

    /// Measured: `SELECT E'x\' , es.a'` is one literal to PostgreSQL. Read
    /// with the other engine's rules it closed at the `\'`, the name after
    /// it was code, and the quote before `AS` opened a literal that ran to
    /// the end.
    #[test]
    fn an_escape_string_is_one_literal_where_the_engine_has_them() {
        let text = "SELECT E'x\\' , es.a' AS s";
        assert_eq!(PG.code_only(text), blanked(text, &["E'x\\' , es.a'"]));
        assert_eq!(MSSQL.code_only(text), blanked(text, &["'x\\'", "' AS s"]));
        // A doubled quote inside one does not close it either.
        assert_eq!(
            PG.code_only("E'a''b' x"),
            blanked("E'a''b' x", &["E'a''b'"])
        );
        // And the prefix has to be a token of its own: `note'x'` is a name
        // followed by a plain literal, whose backslash is a character.
        assert_eq!(
            PG.code_only("note'x\\' y"),
            blanked("note'x\\' y", &["'x\\'"])
        );
    }

    /// A routine's body is a dollar-quoted string on this engine, and the
    /// scans are about what it says; so the one after `AS` is code, and what
    /// is inside it is lexed as code — its own literals blanked, an escape
    /// string by the escape rule. Every other dollar-quoted string is a
    /// datum, and a datum is blanked: measured, a view may not write `AS $x$`
    /// where an alias goes, so the word tells the two apart.
    #[test]
    fn a_dollar_quoted_string_is_a_body_after_the_word_as_and_a_datum_elsewhere() {
        let body = "() RETURNS int LANGUAGE sql AS $$ SELECT app.f('x', E'y\\'z') $$";
        // The tags go with the literals: a delimiter is not a name.
        assert_eq!(
            PG.code_only(body),
            blanked(body, &["$$", "'x'", "E'y\\'z'"])
        );
        let tagged = "AS $a$ SELECT app.f(1) $a$";
        assert_eq!(PG.code_only(tagged), blanked(tagged, &["$a$"]));
        let datum = "SELECT $$ es.a $$ AS t, $x$es.a$x$ AS u";
        assert_eq!(
            PG.code_only(datum),
            blanked(datum, &["$$ es.a $$", "$x$es.a$x$"])
        );
        // A default in the argument list is a datum, and the body after it is
        // still the body; a comment between `AS` and the body is no
        // objection, and `has` is not the word.
        let routine = "(a text DEFAULT $x$es.a$x$) RETURNS int AS /* c */ $$ SELECT es.b('q') $$";
        assert_eq!(
            PG.code_only(routine),
            blanked(routine, &["$x$es.a$x$", "/* c */", "'q'", "$$"])
        );
        let has = "SELECT * FROM es.has $$ es.a $$";
        assert_eq!(PG.code_only(has), blanked(has, &["$$ es.a $$"]));
        // Nor is a type named `as\u{a0}` applied to a string: the gap before
        // the string is ASCII whitespace, and the non-breaking space is a
        // name byte (measured, a valid view).
        let nbsp = "SELECT as\u{a0} $$ es.a $$ AS t";
        assert_eq!(PG.code_only(nbsp), blanked(nbsp, &["$$ es.a $$"]));
        // And a datum inside the body is a datum.
        let nested = "AS $b$ SELECT $$ es.a $$ $b$";
        assert_eq!(
            PG.code_only(nested),
            blanked(nested, &["$$ es.a $$", "$b$"])
        );
        // `$` inside an identifier is a name byte on either engine, and a
        // `$` that opens no tag is code.
        assert_eq!(PG.code_only("SELECT a$b$c FROM t"), "SELECT a$b$c FROM t");
        assert_eq!(PG.code_only("SELECT $1.00 FROM t"), "SELECT $1.00 FROM t");
        // SQL Server has no dollar quoting: the text is code.
        assert_eq!(MSSQL.code_only(datum), datum);
    }

    #[test]
    fn a_plain_routine_body_decodes_quotes_without_exposing_its_data() {
        let definition = "(arg text DEFAULT 'app.default_data()') RETURNS text
            AS /* body */ 'SELECT app.\"a''b\"(), ''app.inner_data()'';'
            LANGUAGE sql";
        let code = PG.code_only(definition);
        assert!(code.contains("app.\"a'b\"()"), "{code}");
        assert!(!code.contains("default_data"), "{code}");
        assert!(!code.contains("inner_data"), "{code}");
        assert_eq!(code.len(), definition.len());
        assert_eq!(code.find("LANGUAGE"), definition.find("LANGUAGE"));
        assert_eq!(code.matches('\n').count(), definition.matches('\n').count());
        assert!(!MSSQL.code_only(definition).contains("a'b"));

        for datum in [
            "SELECT 'app.datum()' AS value",
            "SELECT as\u{a0} 'app.datum()' AS value",
            "AS $$ SELECT 'app.datum()' $$",
            "AS 'SELECT $$app.datum()$$'",
        ] {
            assert!(!PG.code_only(datum).contains("app.datum"), "{datum}");
        }
    }

    #[test]
    fn native_language_operands_are_data_on_either_side_of_the_body() {
        for language in [
            "c",
            "internal",
            "C",
            "INTERNAL",
            "\"c\"",
            "'internal'",
            "U&\"c\"",
            "U&\"\\0063\"",
            "U&\"intern!0061l\" UESCAPE '!'",
            "E'\\x63'",
            "U&'intern!0061l' UESCAPE /* gap */ E'!'",
            "$lang$internal$lang$",
            "U&\"intern!0061l\" UESCAPE /* gap */ E'!'",
            "/* outer /* nested */ end */ c",
            "-- language name\r\ninternal",
        ] {
            for body in ["'app.native_symbol'", "$$app.native_symbol$$"] {
                for definition in [
                    format!("() RETURNS int LANGUAGE {language} AS {body}"),
                    format!("() RETURNS int AS {body} LANGUAGE {language}"),
                ] {
                    let code = PG.code_only(&definition);
                    assert!(!code.contains("native_symbol"), "{definition}: {code}");
                    assert_eq!(code.len(), definition.len());
                }
            }
        }
        for definition in [
            "() RETURNS int AS 'SELECT app.f(), ''LANGUAGE internal''' LANGUAGE sql",
            "() RETURNS int LANGUAGE sql AS $$ SELECT app.f(), 'LANGUAGE c' $$",
            "(language internal) RETURNS int LANGUAGE sql AS 'SELECT app.f()'",
            "() RETURNS int LANGUAGE sql AS 'SELECT app.f()' /* LANGUAGE c */",
            "() RETURNS int LANGUAGE sql AS 'SELECT app.f()' SET \"language\" = 'c'",
            "() RETURNS int LANGUAGE \"INTERNAL\" AS 'SELECT app.f()'",
            "() RETURNS int LANGUAGE 'C' AS 'SELECT app.f()'",
            "() RETURNS int LANGUAGE U&\"s!0071l\" UESCAPE '!' AS 'SELECT app.f()'",
        ] {
            assert!(PG.code_only(definition).contains("app.f()"), "{definition}");
        }
        // An unfinished declaration should still be safe to scan.
        assert_eq!(PG.code_only("LANGUAGE \""), "LANGUAGE \"");
    }

    #[test]
    fn continued_body_pieces_form_one_source_before_its_literals_are_blanked() {
        for gap in ["\n", "\r", "\r\n", " -- comment\n", " -- /* comment\r "] {
            let definition = format!(
                "() RETURNS text AS 'SELECT app.'{gap}'f(), ''app.'{gap}'datum()''' LANGUAGE sql"
            );
            let code = PG.code_only(&definition);
            assert!(code.contains("app.f()"), "{code}");
            assert!(!code.contains("datum()"), "{code}");
            assert_eq!(code.len(), definition.len());
            assert_eq!(code.find("LANGUAGE"), definition.find("LANGUAGE"));
            for newline in ['\n', '\r'] {
                assert_eq!(
                    code.matches(newline).count(),
                    definition.matches(newline).count()
                );
            }
        }
        for gap in [" ", "\t", " /* x */\n", "\n/* x */", "\u{a0}\n"] {
            let definition = format!("AS 'SELECT app.'{gap}'f()'");
            assert!(
                !PG.code_only(&definition).contains("app.f()"),
                "{definition}"
            );
        }
    }

    #[test]
    fn prefixed_bodies_decode_source_before_blanking_its_string_data() {
        for body in [
            r"E'SELECT app.\146(), \'app.datum()\''",
            r"E'SELECT app.\x66(), ''app.datum()'''",
            r"E'SELECT app.\u0066(), ''app.datum()'''",
            r"E'SELECT app.\U00000066(), ''app.datum()'''",
            "E'SELECT app.'\n'\\x66(), ''app.datum()'''",
            r"U&'SELECT app.\0066(), ''app.datum()'''",
            r"U&'SELECT app.!0066(), ''app.datum()''' UESCAPE /* gap */ E'!'",
        ] {
            let definition = format!("() RETURNS text AS {body} LANGUAGE sql");
            let code = PG.code_only(&definition);
            assert!(code.contains("app.f()"), "{definition}: {code}");
            assert!(!code.contains("datum()"), "{code}");
            assert_eq!(code.len(), definition.len());
            assert_eq!(code.find("LANGUAGE"), definition.find("LANGUAGE"));
        }
        // A decoded newline ends the body's comment even though its outer
        // spelling contains no physical newline.
        assert!(
            PG.code_only(r"AS E'-- comment\nSELECT app.f()'")
                .contains("app.f()")
        );
        let data = "AS $$ SELECT U&'app.'\n'f()' UESCAPE /* data clause */ E'!' $$";
        let code = PG.code_only(data);
        assert!(!code.contains("app."), "{code}");
        assert!(!code.contains("UESCAPE"), "{code}");
        assert_eq!(code.len(), data.len());
    }

    #[test]
    fn escape_decoding_preserves_bytes_piece_boundaries_and_unicode_pairs() {
        for (spelling, value) in [
            (r"E'\b\f\n\r\t\\\'\q'", "\u{8}\u{c}\n\r\t\\'q"),
            ("E'\\x'\n'63'", "x63"),
            ("E'\\xc3'\n'\\xa9'", "é"),
            (r"E'\uD83D\uDE00'", "😀"),
            (r"E'\U0001F600'", "😀"),
            (r"U&'!D83D!DE00' UESCAPE '!'", "😀"),
        ] {
            let literal = super::sql_string(spelling, 0).unwrap();
            assert_eq!(literal.contents, value, "{spelling}");
            assert_eq!(literal.end, spelling.len());
        }
        for invalid in [
            r"E'\x00'",
            r"E'\xff'",
            r"E'\uD800'",
            r"E'\uDC00'",
            r"E'\UFFFFFFFF'",
            r"U&'\0000'",
            r"U&'a' UESCAPE 'ab'",
            "E'unclosed",
            "B'0101'",
            "N'source'",
        ] {
            assert!(super::sql_string(invalid, 0).is_none(), "{invalid}");
        }
    }

    #[test]
    fn expression_parentheses_cannot_escape_a_wrapper_but_noncode_does_not_count() {
        for text in ["x) OR (x", "(x", "x)", ")("] {
            assert!(!PG.parentheses_balanced(text), "{text}");
        }
        for text in [
            "((x)::integer)",
            "nullif(x, '(' /* ) /* ( */ ) */)::integer",
            "(x || E'\\'(' || $tag$)($tag$)",
            "(x -- )\n)",
            r#"("co""l) (")"#,
        ] {
            assert!(PG.parentheses_balanced(text), "{text}");
        }
        assert!(MSSQL.parentheses_balanced("([a]]b)(])"));
        assert!(
            !PG.parentheses_balanced("a[(]"),
            "PG brackets are subscripts"
        );
    }

    #[test]
    fn a_quoted_identifier_is_kept_and_a_bracket_is_only_a_quote_where_it_quotes() {
        let text = "SELECT (ARRAY['a]b'])[1], \"es\".\"a\"";
        assert_eq!(PG.code_only(text), blanked(text, &["'a]b'"]));
        let bracketed = "SELECT [dbo].[a]]b], 'x'";
        assert_eq!(MSSQL.code_only(bracketed), blanked(bracketed, &["'x'"]));
    }

    /// Measured: `FROM dq.U&"\007a"` and `FROM U&"dq".U&"!007a" UESCAPE '!'`
    /// select from `dq.z`, so the scan sees the name and not its spelling —
    /// at the same offsets, the difference padded. A spelling that does not
    /// decode, and a `u&` that continues a name, are left as they are; and
    /// SQL Server has no such form.
    #[test]
    fn a_unicode_escaped_identifier_is_read_as_the_name_it_spells() {
        assert_eq!(
            PG.code_only("SELECT * FROM app.U&\"\\007a\" WHERE 1"),
            "SELECT * FROM app.\"z\"       WHERE 1"
        );
        assert_eq!(
            PG.code_only("FROM u&\"app\".U&\"!007a\" UESCAPE '!' x"),
            "FROM \"app\"  .\"z\"                   x"
        );
        // A doubled quote inside, and an escape that spells a quote: both
        // are one quote in the name, spelled doubled again.
        assert_eq!(PG.code_only("U&\"a\"\"\\0022b\""), "\"a\"\"\"\"b\"     ");
        // A line break in the span survives, at the end of it.
        assert_eq!(
            PG.code_only("U&\"!007a\"\nUESCAPE '!' x"),
            "\"z\"                 \n x"
        );
        // Not a Unicode-escaped identifier: a name that ends in `u&` is an
        // operator's operand, and a `\` that spells nothing does not decode.
        assert_eq!(PG.code_only("xu&\"a\""), "xu&\"a\"");
        assert_eq!(PG.code_only("U&\"\\00G1\""), "U&\"\\00G1\"");
        assert_eq!(
            MSSQL.code_only("SELECT * FROM U&\"\\007a\""),
            "SELECT * FROM U&\"\\007a\""
        );
    }

    /// Measured: `N'x'`, `B'101'`, `X'1F'`, `U&'d\0061ta'` and `E'y'` are
    /// literals, and `note'x'` is the type `note` applied to a string. The
    /// prefix goes with its literal; a name before a literal stays.
    #[test]
    fn a_literals_prefix_is_blanked_with_it_and_a_name_before_one_is_not() {
        let text = "SELECT N'x', b'101', X'1F', u&'d\\0061ta', E'y', note'x', áE'a', e";
        assert_eq!(
            PG.code_only(text),
            blanked(
                text,
                &[
                    "N'x'",
                    "b'101'",
                    "X'1F'",
                    "u&'d\\0061ta'",
                    "E'y'",
                    "'x'",
                    "'a'"
                ]
            )
        );
        // SQL Server has the national prefix and nothing else.
        let tsql = "SELECT N'x', E'y'";
        assert_eq!(MSSQL.code_only(tsql), blanked(tsql, &["N'x'", "'y'"]));
    }

    /// A `UESCAPE 'x'` belongs to the `U&'…'` it follows: measured,
    /// `U&'d!0061ta' UESCAPE '!'` is the string `data`. Left as code the word
    /// matched a module named `uescape`, drew an edge that was not there, and
    /// with the real edge the other way a cycle put the dependent first.
    #[test]
    fn a_uescape_clause_is_part_of_the_literal_it_follows() {
        let text = "SELECT U&'d!0061ta' UESCAPE '!' AS s FROM es.z";
        assert_eq!(
            PG.code_only(text),
            blanked(text, &["U&'d!0061ta' UESCAPE '!'"])
        );
        // The keyword is the engine's, in any case: measured, a lower-cased
        // `uescape` is the same clause — and that is the spelling a module
        // named `uescape` collides with at every case pass.
        let lower = "SELECT U&'d!0061ta' uescape '!' AS s";
        assert_eq!(
            PG.code_only(lower),
            blanked(lower, &["U&'d!0061ta' uescape '!'"])
        );
        // The clause may be on the next line, and the break survives.
        let wrapped = "SELECT U&'x'
UESCAPE '!' AS s";
        assert_eq!(
            PG.code_only(wrapped),
            blanked(wrapped, &["U&'x'", "UESCAPE '!'"])
        );
        // Only after a Unicode string: a plain literal is followed by code,
        // and a name that merely starts with the word is a name.
        let plain = "SELECT 'x' UESCAPE FROM es.uescape";
        assert_eq!(PG.code_only(plain), blanked(plain, &["'x'"]));
        let longer = "SELECT U&'x' uescapes FROM t";
        assert_eq!(PG.code_only(longer), blanked(longer, &["U&'x'"]));
        // An escape the engine refuses is no clause: measured, a quote, a
        // `+`, a hex digit and whitespace are all refused. The word then
        // stays code and what follows it is read as the ordinary literal it
        // lexically is — the statement is one the engine refuses either way.
        for quoted in ["'+'", "'a'", "''''"] {
            let text = format!("SELECT U&'x' UESCAPE {quoted}");
            assert_eq!(
                PG.code_only(&text),
                blanked(&text, &["U&'x'", quoted]),
                "{text}"
            );
        }
        // A doubled quote inside the literal is a quote of its own, and the
        // clause still follows the real closing quote: measured,
        // `U&'a''b' uescape '!'` is the string `a'b`.
        let doubled = "SELECT U&'a''b' AS s";
        assert_eq!(PG.code_only(doubled), blanked(doubled, &["U&'a''b'"]));
        let both = "SELECT U&'a''b' uescape '!' AS s FROM es.z";
        assert_eq!(PG.code_only(both), blanked(both, &["U&'a''b' uescape '!'"]));
        // And a plain literal's doubled quote opens no lookahead at all.
        let plain_doubled = "SELECT 'a''b' uescape '!' AS s";
        assert_eq!(
            PG.code_only(plain_doubled),
            blanked(plain_doubled, &["'a''b'", "'!'"])
        );
        // SQL Server has no such literal, so the word stays code.
        let tsql = "SELECT N'x' UESCAPE";
        assert_eq!(MSSQL.code_only(tsql), blanked(tsql, &["N'x'"]));
    }

    #[test]
    fn comments_are_blanked_and_line_structure_survives() {
        let text = "SELECT 1 -- es.a\nFROM /* a /* es.a */ c */ es.b";
        assert_eq!(
            PG.code_only(text),
            blanked(text, &["-- es.a", "/* a /* es.a */ c */"])
        );
        for open in ["'unterminated", "E'x\\'", "/* open", "\"open"] {
            assert_eq!(PG.code_only(open).len(), open.len(), "{open}");
        }
    }

    /// The literals a text holds, decoded, and nothing a comment or a quoted
    /// identifier holds (DEC-1364.1).
    #[test]
    fn string_literals_are_read_and_comments_and_names_are_not() {
        let lexicon = PG;
        assert_eq!(
            lexicon.string_literals(
                "a || 'x''y' || E'p\\'q' || $t$d$t$ || note'z' -- 'c'\n /* 'b' /* 'n' */ */ \"q'\""
            ),
            ["x'y", "p'q", "d", "z"]
        );
        assert_eq!(lexicon.string_literals("N'n' || U&'\\0061'"), ["n", "a"]);
        // A Unicode identifier's escape clause is part of the name.
        assert!(
            lexicon
                .string_literals("U&\"_0061\" UESCAPE '_' * 2")
                .is_empty()
        );
        assert_eq!(
            lexicon.string_literals("U&\"_0061\" UESCAPE '_' || 'x'"),
            ["x"]
        );
        assert!(lexicon.string_literals("a * 2 -- 'x'").is_empty());
    }

    #[test]
    fn literal_spans_cover_whole_tokens_and_skip_comments_and_identifiers() {
        let tokens = [
            "'x''y'",
            r"E'x\'y'",
            r"U&'x!0061' UESCAPE '!'",
            "$tag$x$tag$",
            "'x'\n'y'",
            "B'101'",
            "X'ff'",
            "N'x'",
            "'same'",
            "'same'",
        ];
        let text = format!(
            "\"é'\" /* 'ignored' */ {} -- 'ignored'\n",
            tokens.join(" || ")
        );
        let spans = PG.string_literal_spans(&text);
        assert_eq!(
            spans.iter().map(|s| &text[s.clone()]).collect::<Vec<_>>(),
            tokens
        );
        assert!(spans.windows(2).all(|s| s[0].end < s[1].start));
        assert_eq!(
            PG.string_literals(&text),
            [
                "x'y", "x'y", "xa", "x", "xy", "101", "ff", "x", "same", "same"
            ]
        );
        for text in [
            "status -- 'fake'",
            "/* 'fake' /* $$fake$$ */ */ status",
            r#"U&"_0061" UESCAPE '_'"#,
            "\"'fake'\"",
            "'unterminated",
        ] {
            assert!(PG.string_literal_spans(text).is_empty(), "{text}");
        }
    }

    #[test]
    fn routine_argument_keys_keep_raw_type_arguments_and_references_distinct() {
        for spelling in [
            "kind(\"arg\n\\\u{1b}\u{9b}\u{200b}名前\")",
            "app.\"type\n\\\u{1b}\u{9b}\u{200b}名前\"",
        ] {
            let arg: RoutineArg = spelling.parse().unwrap();
            let shown: RoutineArg = pbps_model::escape::Escaped(spelling)
                .to_string()
                .parse()
                .unwrap();
            assert_ne!(arg, shown);
            let normalized = MinimalDialect.normalize_routine_arg(&arg).unwrap();
            assert_eq!(normalized, arg);
            assert_ne!(normalized, shown);
            let keys = std::collections::BTreeMap::from([(normalized, "raw"), (shown, "shown")]);
            assert_eq!(keys.len(), 2);
            assert_eq!(keys.get(&arg), Some(&"raw"));
        }
    }

    /// The scan `pbps-mssql` kept for itself before it used this one: the
    /// length of the comment `s` opens, with the subtraction guarded.
    fn reference_block_comment(s: &str) -> Option<usize> {
        let bytes = s.as_bytes();
        let (mut depth, mut i) = (0usize, 0usize);
        while i + 1 < bytes.len() {
            match (bytes[i], bytes[i + 1]) {
                (b'/', b'*') => {
                    depth += 1;
                    i += 2;
                }
                (b'*', b'/') if depth > 0 => {
                    depth -= 1;
                    i += 2;
                    if depth == 0 {
                        return Some(i);
                    }
                }
                _ => i += 1,
            }
        }
        None
    }

    #[test]
    fn a_block_comment_ends_where_the_reference_scan_says_for_every_short_text() {
        // Every text up to nine characters over the characters that decide the
        // answer, plus a multi-byte one (an offset must stay on a boundary).
        let alphabet = ["/", "*", "a", "\u{e9}"];
        let mut level = vec![String::new()];
        let mut compared = 0;
        for _ in 0..9 {
            level = level
                .iter()
                .flat_map(|t| alphabet.iter().map(move |c| format!("{t}{c}")))
                .collect();
            for text in level.iter().filter(|t| t.starts_with("/*")) {
                assert_eq!(
                    closing_block_comment(text, 0),
                    reference_block_comment(text),
                    "{text:?}"
                );
                compared += 1;
            }
        }
        assert!(compared > 20_000, "{compared}");
    }

    #[test]
    fn a_block_comment_nests_and_a_slash_star_slash_does_not_close_itself() {
        assert_eq!(closing_block_comment("/* a /* b */ c */ 1", 0), Some(17));
        assert_eq!(closing_block_comment("/*/ x */", 0), Some(8));
        assert_eq!(closing_block_comment("/* a /* b */ c", 0), None);
        assert_eq!(closing_block_comment("/* never", 0), None);
        assert_eq!(closing_block_comment("x /* \u{e9} */ y", 2), Some(10));
    }

    #[test]
    fn an_unmatched_closer_is_no_comment_and_never_panics_or_wraps() {
        // At depth zero a `*/` is skipped, not subtracted from.
        assert_eq!(closing_block_comment("*/", 0), None);
        assert_eq!(closing_block_comment("*/ a", 0), None);
        assert_eq!(closing_block_comment("a */ b */", 0), None);
        // A comment that opens after the stray closer is still read whole.
        assert_eq!(closing_block_comment("*/ /* x */", 0), Some(10));
    }
}
