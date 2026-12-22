//! The domain model of `pbps`.
//!
//! # The boundaries of this layer
//!
//! - **Dialect-agnostic**. There is no T-SQL or PostgreSQL knowledge here. Type
//!   strings are parsed *syntactically* only (name + arguments); "is `nvarchar` a
//!   valid type" and "does `int → bigint` count as narrowing" belong to
//!   `pbps-dialect`. The one thing that lives here and looks like engine
//!   knowledge is a pure question over a plan that more than one crate asks
//!   (`temporal`, `column_adds`, `table_expressions`, DEC-2798.48): it is
//!   stated in model terms (a finite retention, a cascading key), never in an
//!   engine's, so the engine's step and a neutral default share one selector.
//! - **No spans**. Source locations from load time stay in `pbps-load` and never
//!   enter the model. The reason is that `Schema` must be comparable with `==`
//!   directly (both diff and drift detection rely on it), and carrying spans
//!   would make two semantically identical schemas unequal.
//! - **Serializes to JSON** (the identity file and the `__pbps_state` snapshot),
//!   not YAML. The YAML shape differs from the model — map keys act as names,
//!   fields have defaults — and `pbps-load` owns the conversion between them.
//!
//! # Determinism
//!
//! Every collection is a `BTreeMap` / `BTreeSet` so that serialized output is
//! stable: the identity file is committed to git, and shifting order would
//! manufacture phantom diffs. The one exception is `Table::columns`, which uses
//! `IndexMap` to preserve declaration order because that affects the column
//! layout of `CREATE TABLE` — an order equality ignores, and which
//! [`state_checksum`] therefore sorts away before hashing (DECISIONS 238).

/// The published schema of a type that crosses JSON as one bare string.
///
/// Written out for types whose `Serialize` is hand-written, where a derive
/// would describe a shape the wire never has. The fingerprint of the persisted
/// formats (`format_fingerprint`) hashes these schemas, so a type that is a
/// string on the wire must say so (#2412).
macro_rules! string_json_schema {
    ($($ty:ty),+ $(,)?) => {$(
        impl schemars::JsonSchema for $ty {
            fn inline_schema() -> bool {
                <String as schemars::JsonSchema>::inline_schema()
            }
            fn schema_name() -> std::borrow::Cow<'static, str> {
                <String as schemars::JsonSchema>::schema_name()
            }
            fn schema_id() -> std::borrow::Cow<'static, str> {
                <String as schemars::JsonSchema>::schema_id()
            }
            fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
                <String as schemars::JsonSchema>::json_schema(generator)
            }
        }
    )+};
}

pub mod adoption;
pub mod baseline_evidence;
pub mod change;
pub mod column_adds;
mod column_wire;
pub mod data;
pub mod data_work;
pub mod declared;
pub mod dependency;
pub mod diagnostic;
pub mod drift;
pub mod escape;
pub mod extension_provider;
pub mod finding;
pub mod fingerprint;
pub mod format;
pub mod ids;
pub mod ids_check;
pub mod ids_merge;
pub mod ids_tree;
pub mod intent;
pub mod kinds;
pub mod managed_type;
pub mod module;
pub mod name;
pub mod name_only;
pub mod name_slots;
pub mod object_ref;
pub mod operation;
pub mod part_effects;
pub mod partitions;
pub mod physical_sources;
pub mod plan;
pub mod plan_names;
mod presence;
pub mod project;
pub mod reason;
pub mod rebuild;
pub mod rebuild_ops;
pub mod rehearsal;
pub mod rename;
pub mod resolver;
pub mod role;
pub mod role_mapping;
pub mod schema;
pub mod search;
pub mod sequence;
pub mod state;
pub mod storage;
pub mod stored_layout;
pub mod strategy;
pub mod table_expressions;
pub mod target_assertion;
pub mod temporal;
pub mod text;
pub mod types;
pub mod uid;
pub mod value_change;
pub mod zone;

pub use change::{
    AddedRole, CatalogObject, CellAfter, Change, ChangeSet, ColumnChange, ColumnField,
    ColumnPromise, CommentTarget, CommentedConstraint, ConstraintChange, DEFAULT_REBUILD_MAX_ROWS,
    DetachedKind, DetachedName, Dropped, ExtensionChange, GrantChange, IndexChange, IndexPart,
    ModuleAfter, ModuleChange, ModuleEdit, NumberingKind, Part, PartAfter, PartChange,
    PartDefinition, PartitionChange, PermissionChange, PlannedChange, PolicyChange, Presence,
    Provenance, PublicAccess, Restated, RiskClass, RoleChange, RoutineOrigin, RowAfter, RowChange,
    RowSecurityOrigin, RowidColumns, SearchChange, StoredRetype, TableChange, TablePropertyChange,
    TypeChange, TypeValueChange,
};
pub use data::{
    Cell, DataMode, DataScope, DataScopes, ObservedRow, ObservedRows, ObservedTable, Row,
    RowConflict, RowKey, RowScope, TableData, Value,
};
pub use data_work::{DataWorkError, DataWorkIdentity, DataWorkOutcome, DataWorkRecord};
pub use declared::{Binding, Bindings, Declared, DeclaredExpressions, DeclaredPolicyExpressions};
pub use drift::{DriftBaseline, DriftReport};
pub use extension_provider::{
    ExtensionDropFacts, ExtensionProvider, ExtensionUpdateFacts, ProviderMember,
};
pub use finding::{Finding, Severity};
pub use ids::{
    ColumnsOfTable, Conversion, DropGuard, DropRequirement, ExclusionRetirement, IdsFile, IdsIndex,
    Move, Tombstone, ValidIds,
};
pub use intent::Intent;
pub use managed_type::{DomainDelta, DomainHalf, EnumPlacement, EnumRebuildStep, ManagedType};
pub use module::{
    Hints, Module, ModuleDeps, ModuleId, ModuleIdError, ModuleKind, ModuleOptions, ModuleRestate,
    ObjectName, PublicExecute, RebuildFacts, RoutineArg, RoutineArgError, RoutineId,
};
pub use name::{
    ColumnName, ColumnRef, NameError, ObjectLocalName, RoleName, TableName, check_segment,
};
pub use name_only::{Difference, Differences, Differs, NameOnly, NameOnlyChange, NameOnlyDrift};
pub use partitions::Partitions;
pub use plan::{
    DeclaredTypeBefore, DeclaredTypePin, ExtensionChangePin, ExtensionDropPin, ExtensionPin,
    PlanBaseline, PlanMode, PlanOrigin, ProviderKind, ProviderPin, RoutinePin, RoutinePins,
    SavedPlan, TypePin, TypeProvider, TypeRoutine, drift_checksum, state_checksum,
    wire_fingerprint,
};
pub use reason::{Reason, ReasonError};
pub use rebuild::{ColumnShape, Rebuild, RebuildIdentities};
pub use rebuild_ops::{
    AnalyzeTableTree, BuildPartitionedIndex, ColumnLineage, ColumnStage, CopyColumn, CopySource,
    CopyStage, CopyTableRows, IntermediateAddress, PartitionIndexClone, PartitionIndexDefinition,
    RebuildPartitionedTable, RebuildRelation,
};
pub use rehearsal::{AuthorizationRehearsal, Rehearsal};
pub use rename::Renames;
pub use role::{GrantTarget, Permission, Role};
pub use schema::{
    BareExpressionKey, BoundDatum, CheckConstraint, Clustered, Collation, Column, ComputedColumn,
    ExclusionConstraint, ExclusionKey, ExclusionTiming, Extension, Filegroup, ForeignKey,
    Generated, Identity, Index, IndexColumn, IndexKey, IndexMethod, ListDatum, OwnedSequence,
    PartDescriptions, PartitionBound, PartitionBy, PartitionColumn, PartitionOf, PartitionStrategy,
    PolicyCommand, PolicyRoles, PrimaryKey, ReferentialAction, ReplicaIdentity, Retention,
    RetentionUnit, RowPolicy, RowSecurity, Schema, SequenceOptions, SystemTime, SystemVersioning,
    Table, TypeDescriptions, UniqueConstraint, ValueSource,
};
pub use search::{SearchCensus, SearchKind, SearchName, SearchObject, SearchRef};
pub use sequence::Sequence;
pub use state::{StagedProgress, StateKind, StateSnapshot, Unreadable, check_readable_version};
pub use stored_layout::{StoredKey, StoredLayout};
pub use strategy::{Revalidate, Strategies, Strategy};
pub use target_assertion::{AssertionOutcome, TargetAssertion};
pub use text::Text;
pub use types::{
    CollationName, ColumnType, OpClassRef, OperatorRef, TypeArg, TypeParseError, TypeRef,
};
pub use uid::{Uid, UidError, UidKind};
pub use value_change::ValueChange;
pub use zone::{SessionZone, ZoneError};

pub use project::{DatabaseMap, DatabaseName, InDatabase, ProjectSchemas, UidReservations};
pub mod retained;
pub use retained::{ExpressionTarget, RenameAnchor, RetainedExpression};
