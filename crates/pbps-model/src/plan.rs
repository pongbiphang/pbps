//! The saved plan (SPEC §7.3) — what the deployment gate approves, and the only
//! thing `apply` will run.
//!
//! # Two checksums, two different jobs
//!
//! - [`state_checksum`] fingerprints the **environment** the plan was computed
//!   against. `apply` recomputes it from the live database and refuses when it
//!   differs: that is the drift check, and it is what makes a flag as coarse as
//!   `--allow rename,destructive` safe — what gets approved is exactly the plan
//!   approved at the gate, no more and no less.
//! - [`wire_fingerprint`] fingerprints the **plan**. It goes into the ledger so the
//!   record can answer "which plan ran here" without storing the plan twice.
//!
//! Neither checksum is stored inside the file it describes: a self-referential
//! digest is a digest of nothing. `wire_fingerprint` is computed from the file as
//! read, and the state checksum in [`PlanBaseline`] describes the database, not
//! the plan.
//!
//! # Why an offline plan can never be applied
//!
//! [`PlanOrigin::Preview`] is not a warning label that `apply` may be talked out
//! of. A preview's baseline is a git revision or a state file, so its checksum
//! describes something that is not the target environment at all — comparing it
//! would be theatre. `apply` rejects a preview outright and says to run
//! `plan --db`.

use schemars::JsonSchema;
use std::collections::BTreeMap;

use sha2::{Digest, Sha256};

use crate::change::ChangeSet;
use crate::ids::IdsFile;
use crate::object_ref::ObjectEdges;
use crate::schema::Schema;
use crate::zone::SessionZone;

/// The current plan-file format version.
///
/// The number is a release label, and what tells two builds apart is the fingerprint
/// recorded beside it (DEC-2412.2, DEC-2412.3). The history below is kept as written and
/// takes no new line: history lives in DEC entries, and a change adds neither a line nor a
/// number here until a release has frozen one.
///
/// Bumped to 2 when `mode` and `strategy` arrived. Both change what *executing*
/// the plan does, and serde would let an older `apply` read the file, ignore the
/// unknown fields, and run a staged plan inside a transaction with the reviewed
/// online strategy silently dropped. `apply` compares this exactly, so an older
/// deployment host refuses the artifact instead.
///
/// Bumped to 3 when the post-plan module dependency annotations joined the
/// artifact. A connected plan needs the baseline annotations to order drops,
/// and the state written after apply needs the new ones for the next plan.
///
/// Bumped to 4 for everything Phase 4 puts in the file: `data`, which says
/// which tables' rows the state recorded after the apply has to cover, and
/// the guard each row change carries — `InsertRow`'s `defaults` and `types`,
/// `UpdateRow`'s `types` and `after_types`, `DeleteRow`'s `row`, `types` and
/// `after_types` (DECISIONS 133, 136, 137, 140, 143, 149). Every one of them
/// is `#[serde(default)]`, so an older `apply` reads the file, drops them
/// silently, and executes the same DML with none of its preconditions or
/// postconditions — recording, on top of that, a state with no rows in it and
/// leaving every later `verify` blind to what it had just written. That is
/// the exact failure this number exists to prevent.
///
/// One bump covers them all: they arrived in one release cycle, and a version
/// per guard would invalidate saved plans seven times over for one story. It
/// covers the type *pair* on `UpdateRow` and `DeleteRow` too, which changes
/// what `types` means rather than adding a field — a reader without it would
/// take `types` for the type the column has now, and hold a retyped cell to
/// the old type's spelling of a value the engine has already converted
/// (DECISIONS 149).
/// Bumped to 5 with the state's own bump to 6: a saved plan carries a
/// `Schema` and a `ChangeSet`, and both spell a module's identity the new way
/// (ADR-0009 §1, DECISIONS 203). An older `apply` reading this file would take
/// a trigger's three-part key for a name it cannot parse; a newer one reading
/// an older file would take `app.audit` for a view. Neither is a partial reading, so
/// the number moves.
///
/// Bumped to 6 when [`state_checksum`] began sorting a table's columns
/// (DECISIONS 238). This is the one artifact carrying a fingerprint *written*
/// by one build and *recomputed* by another: `apply` compares
/// `baseline.checksum` against what it computes from the live database, so a
/// version 5 plan — whose string came from the order-sensitive algorithm —
/// read by this build would be refused as drift against a database nobody had
/// touched, and a version 6 plan read by an older build would be refused the
/// same way in the other direction. Neither refusal names the real reason,
/// which is what this number is for: the plan is turned away as a format this
/// build does not understand, and the remedy is the one that was always
/// right for a stale artifact — run `plan --db` again and take the new plan
/// through the gate.
///
/// Bumped to 7 when intrinsic risk derivation began classifying `DropUnique`
/// as destructive. A version 6 plan can carry no risk for that change, while
/// this build derives `destructive`; without this bump, `validate_saved_plan`
/// would reject it as an edited or broken artifact instead of identifying it as
/// stale and asking for a new plan.
///
/// Bumped to 8 for `DeleteRow::dropped`, a separate reviewer-only map of
/// baseline cells whose columns are dropped. Older readers deny unknown
/// change fields; the version identifies that format boundary (DECISIONS 442).
///
/// Bumped to 9 for `GrantChange::PublicExecution`, which is a boundary in both
/// directions (DECISIONS 517). A version 8 reader meets an unknown change
/// variant and calls the file broken, when what it is is newer — the same
/// shape as the field boundary above, one level up. And a version 8 plan
/// read by *this* build is the direction that matters more: it was written
/// before a routine's default `EXECUTE` to `PUBLIC` was anybody's decision,
/// so it creates the routine and says nothing about the grantee, and
/// `validate_saved_plan` finds nothing wrong with it because nothing in it
/// is wrong — it is merely from before the policy. Applying it would leave
/// open exactly what this build exists to close, silently. The number turns
/// it away as a stale format, and the remedy is the one that was always
/// right for a stale artifact: run `plan --db` again and take the new plan
/// through the gate.
///
/// Bumped to 10 for `routine_pins` (DEC-319.1). A version 9 reader would drop
/// the field and apply without checking a single pinned routine, which is the
/// replacement the pins exist to catch. A version 9 plan read by this build
/// has no pins and says nothing about the routines it can reach, and a missing
/// field would read as "nothing to pin". The number turns it away as stale
/// instead.
///
/// Bumped to 11 for the clustered layout (#1178): `SetPrimaryKey`'s
/// `nonclustered`, and `AddUnique`'s and `AddIndex`'s `clustered`, with
/// `Table::clustered` inside a created table's payload. A version 10 reader
/// denies the new fields, and that is the harmless direction. The other is
/// not: a version 10 plan read by this build would deserialize, every key in
/// it clustered by default — and this build now spells `CLUSTERED` where the
/// old one left the layout to the engine, so the same plan could be refused
/// (1902) where it was reviewed as applying, or build a layout nobody
/// reviewed. Turned away as stale; the remedy is a new `plan --db`.
///
/// Bumped to 12 for required analysis provenance and sealed resolver evidence.
/// Omitting analysis must never downgrade a resolved plan to an ordinary one.
///
/// Bumped to 13 for column collations (#1175): `Column::collation` in a
/// created table's or added column's payload, and the collation fields of
/// `AlterColumnType` and `AlterColumnNullability`. A version 12 plan read by
/// this build would restate every `ALTER COLUMN` without a collation, which
/// this build's emitter reads as the database default — moving a collated
/// column to it, the silent reset the fields exist to prevent.
///
/// Bumped to 14 for index methods and operator classes (DEC-1169.1): `method` and
/// each key's `opclass` in an `AddIndex` or created table's payload. An older
/// build would refuse such a plan on an unknown field; the version says why.
///
/// Bumped to 15 for expression index keys (DEC-1169.2): a key written as
/// `expression` in an `AddIndex` or created table's payload.
///
/// Bumped to 16 for generated columns (DEC-1168.1): a column's `generated`
/// in a created table's or added column's payload, and
/// `AlterColumnExpression`.
///
/// Bumped to 17 for SQL Server computed columns (DEC-1174.1): a table's
/// `computed` in a created table's payload, and `AddComputedColumn` and
/// `DropComputedColumn`.
///
/// Bumped to 18 for PostgreSQL replica identities (DEC-1444.1): a table's
/// `replica_identity` in a created table's payload, and
/// `SetReplicaIdentity`. An older build reading such a plan would create a
/// table without the identity it was reviewed with; the version is what
/// refuses it there.
///
/// Bumped to 19 for PostgreSQL table storage parameters (DEC-1441.1): a
/// table's `storage_parameters` in a created table's payload, and
/// `SetStorageParameters`. An older build reading such a plan would create
/// the table without them.
///
/// Bumped to 20 for PostgreSQL index storage parameters (DEC-1442.1): a
/// key's, a unique constraint's and an index's `storage_parameters` in their
/// payloads, and `SetIndexStorageParameters`. An older build reading such a
/// plan would build the index without them.
///
/// Bumped to 21 for PostgreSQL unlogged tables (DEC-1443.1): a table's
/// `unlogged` in a created table's payload, and `SetTablePersistence`. An
/// older build reading such a plan would create the table permanent.
///
/// Bumped to 22 for the closing-manifest evidence shape (#1274,
/// DEC-1274.1): `Qualification::target_environment_after`,
/// `ObjectTransition::references`, managed-closing placeholders and capture
/// rule `postgres-catalog-inputs-v2`. A version 21 resolved plan cannot be
/// read by this build, nor this build's by an older one; the version says
/// why, and the remedy is a new plan.
///
/// Bumped to 23 for SQL Server system-versioned tables (DEC-1176.1): a
/// table's `system_time` in a created table's payload. An older build reading
/// such a plan would create an ordinary table, without its period or history.
///
/// Bumped to 24 for PostgreSQL array columns (DEC-1167.1): a column's type may
/// be `T[]`, which an older build cannot parse.
///
/// Bumped to 25 for PostgreSQL range partitions (DEC-1170.2): a created
/// table's `partition_by` or `partition_of`, which an older build would drop
/// and create an ordinary table.
///
/// Bumped to 26 for partition changes (DEC-1171.1): a dropped table's
/// `detach_from`, without which an older build would drop a partition while
/// still attached, which the engine refuses where a foreign key reaches it.
///
/// Bumped to 27 for `DetachPartition` (DEC-1544.1), a change an older build
/// cannot read.
///
/// Bumped to 28 for a partition's own checks and indexes (DEC-1577.1): a
/// created partition's `checks` and `indexes`, which an older build reads
/// and then does not emit, creating the partition without what the plan
/// approved.
///
/// Bumped to 29 for a partition's own column defaults and NOT NULLs
/// (DEC-1578.1), which an older build cannot read.
///
/// Bumped to 30 for a partition's own persistence and storage parameters
/// (DEC-1580.1): a created partition's `unlogged` and `storage_parameters`,
/// which an older build reads and then does not emit, creating the
/// partition permanent and without them.
///
/// Bumped to 31 for `SetPartitionDefault` and `SetPartitionNotNull`
/// (DEC-1581.1), changes an older build cannot read.
///
/// Bumped to 32 for `AttachPartition` (DEC-1545.1), a change an older build
/// cannot read.
///
/// Bumped to 33 for a foreign key's `restrict` action (DEC-1633.1), which an
/// older build cannot read.
///
/// Bumped to 34 for a partition made beside its DEFAULT partition
/// (DEC-1547.1): a `CreateTable`'s `beside_default`, which an older build
/// cannot read.
///
/// Bumped to 35 for the move a human allowed (DEC-1788.1): a `CreateTable`'s
/// `moves_at_most`, which an older build cannot read and would apply as a
/// move with no bound.
///
/// Bumped to 36 for a parent's `partitions: external` (DEC-1533.1): a created
/// table's `partition_by.external`, which an older build cannot read.
///
/// Bumped to 37 for `SetEnsureKeys` (DEC-1808.1), which older readers cannot
/// decode and older plans can omit even when the managed scope changes.
///
/// Bumped to 38 for the target's session time zone (DEC-1916.1): a
/// baseline's `time_zone`, which an older build cannot read and would apply
/// under UTC pins, storing every offset-less value at another instant.
///
/// Bumped to 39 for `AlterColumnNumbering` (DEC-1889.1), a change an older
/// build cannot read.
///
/// Bumped to 40 for a sequence's bounds, cycle and cache (DEC-1921.1): an
/// identity's or owned sequence's `options`, which an older build reads and
/// then does not emit, creating or retuning the sequence without them.
///
/// Bumped to 41 for LIST and HASH partitioning (DEC-1632.1): a parent's
/// `strategy` and a partition's list or hash bound, which an older build
/// cannot read, or reads as a RANGE parent and creates as one.
///
/// Bumped to 42 for a staged attach's scan-free form (DEC-1638.1): an
/// `AttachPartition`'s `key`, which an older build cannot read, and would
/// otherwise refuse as no pbps plan rather than as a newer one.
///
/// Bumped to 43 for table row-security state (DEC-1172.2). A build must not
/// read those fields and then emit a table without its policies or flags.
///
/// Bumped to 44 for the derived `serial-sequences` permission (DEC-1892.1),
/// which a `Grant` or `Revoke` can carry and an older build cannot read: it
/// should refuse the plan as a newer one, not as malformed.
/// 45 adds created-table policy and row-security operations (DEC-1172.2).
/// Version 46 admits user-type references and pins their prerequisites (DEC-1523.2),
/// including reviewed input-path routine sources and pins (DEC-2181.2).
/// 47 adds standing policy operations and gated row-security risks (DEC-1173.1).
/// 48 adds the identity file's `types` map to `SavedPlan.ids` (DEC-1635.1).
/// 49 pins declared type definitions and lifecycle payloads (DEC-1635.4).
/// 50 pins declared cross-database shapes and their comparison (DEC-2322.1).
/// 51 pins each routine under its own digest instead of one per schema, so a
/// refusal can name the routine (DEC-2333.1).
/// 52 adds executable enum label changes and intermediate definitions (DEC-1635.6).
/// 53 adds the keep-uid enum rebuild steps and the `type-rebuild` risk class (DEC-1635.7).
/// 54 adds a module's `options` (a view's `WITH SCHEMABINDING`, its indexes and
/// clustered key; DEC-2329.1, DEC-2329.3), which an older build reads as
/// unknown and would otherwise drop.
/// 55 adds the in-place domain alteration, one `AlterDomain` per half (DEC-1635.8).
/// 56 adds the keep-uid rebuild of a declared domain: a rebuild step may create a
/// domain, over its base's replacement, and convert a column by assignment
/// (DEC-1635.9).
// 57 pins per-link rebuild conversions and ordered copy stages (DEC-2298.13).
// 58 carries typed retained-expression writebacks (DEC-2354.1).
// 59 extends retained-expression targets to column defaults (DEC-2354.4).
// 60 adds the pinned `CREATE EXTENSION` and its sealed provider manifests (DEC-2447.6).
// 61 adds the explicit `DROP EXTENSION` and the target's manifest and accepted outside
// objects it is sealed with (DEC-2447.8): an older build would refuse the change as unknown.
// 63 adds the pinned `ALTER EXTENSION ... UPDATE TO` and the manifests it is sealed with
// (DEC-2447.10); 62 belongs to another change.
// 64 adds the pinned `ALTER EXTENSION ... SET SCHEMA`, which an older build would refuse as an
// unknown change (DEC-2447.11).
// 66 adds the GiST index method and a column key's collation (DEC-2448.2): an older build
// would read `gist` as an unknown value and drop the collation; 65 belongs to another change.
// 67 adds the package a referenced base type belongs to on a type pin (DEC-2447.12): an older
// build would reject the field as malformed rather than as a newer plan.
// 68 adds a table's exclusion constraints (DEC-2448.3): an older build would drop a table's
// `exclude` from a payload it carries.
// 69 adds the BRIN index method (DEC-2449.1): an older build would read `brin` as an unknown
// value.
// 71 adds the pins of the operator classes a package provides (DEC-2447.14): an older build
// would reject the field as malformed rather than as a newer plan; 70 belongs to another change.
// 71 also carries the indexes a package's drop releases (`DropExtension.index_releases`).
// 72 adds `SetComment`, a table's or a column's `COMMENT ON` from a declared `description`
// (DEC-2729.1): an older build would refuse the change as unknown, and would otherwise run a
// plan that was reviewed with the comment statements missing; 70 and 71 belong to other
// changes.
// 73 adds `SetExclusion`, the add and alter side of an exclusion constraint (DEC-2448.3):
// an older build would not know the change and would drop a table's `exclude` from a payload;
// 72 belongs to another change.
// 76 adds a SQL Server table's, key's and index's `filegroup` (DEC-2813.1), which a plan
// carries inside the table, key or index it creates: an older build would reject the field
// as unknown instead of as a newer plan.
// 78 carries the annotations as `object_deps`, a flat sorted list of reference pairs, in place
// of the module-only `module_deps` (DEC-2469.7): an older build would reject the field as
// unknown; 74 and 75 were reserved and never used, and 76 and 77 belong to other changes.
// 79 adds `CreateSearch` and `DropSearch`, a text search configuration or dictionary created
// or dropped by recorded identity (DEC-2728.2): an older build would refuse them as unknown
// changes; 74 and 77 are unused, and 75, 76 and 78 belong to other changes.
// 80 adds `SetExclusion`'s drop half and `IndexPart::Exclusion` (DEC-2448.4): an older build
// would not know the part, and would refuse a plan that drops a constraint only by chance of
// reading `from` without `to`; 79 is the text search objects'.
// 82 adds a key's `opclass_parameters`, the options of BRIN's minmax-multi and Bloom classes
// (DEC-2449.2): an older build would reject the field as unknown instead of as a newer plan;
// 81 belongs to another change.
// 83 records `format_fingerprint` next to the number (DEC-2412.2). It is the last number
// moved by a change: from here the number moves once per release, and what tells two builds
// apart is the fingerprint.
pub const CURRENT_VERSION: u32 = 83;

/// Where a plan came from. Database provenance permits apply in principle;
/// the executing build must also support its mode and analysis contract.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PlanOrigin {
    /// Computed offline, against a git revision or a state file. A preview for
    /// the MR layer — never applyable.
    Preview,
    /// Computed against the target environment as queried (`plan --db`).
    Database,
    /// Computed against the target with required, sealed resolver evidence.
    ResolvedDatabase,
}

impl PlanOrigin {
    /// Whether the provenance permits apply, independent of a build's support
    /// for the recorded analysis. A resolved artifact still needs guarded apply.
    pub const fn is_applyable(self) -> bool {
        matches!(self, PlanOrigin::Database | PlanOrigin::ResolvedDatabase)
    }
}

/// How a plan is to be executed (ADR-0003 decision 2).
///
/// The default is the rule of SPEC §7.5 and is not weakened by this enum
/// existing: a [`PlanMode::Transactional`] plan is still all or nothing. What
/// [`PlanMode::Staged`] adds is a way through for the operation a transaction
/// cannot hold at all — isolated in a deployment of its own, applied statement
/// by statement with each completion recorded, and resumable.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum PlanMode {
    /// One plan, one transaction, all or nothing.
    #[default]
    Transactional,
    /// One logical change, applied outside a transaction with a per-statement
    /// checkpoint in the ledger.
    Staged,
}

impl PlanMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            PlanMode::Transactional => "transactional",
            PlanMode::Staged => "staged",
        }
    }

    pub const fn is_staged(self) -> bool {
        matches!(self, PlanMode::Staged)
    }
}

impl std::fmt::Display for PlanMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// What the plan was computed against.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PlanBaseline {
    /// Human-readable, for the approver reading the plan at the gate: "prod as
    /// queried", "git HEAD~3".
    pub description: crate::Text,

    /// [`state_checksum`] of the baseline. `apply` recomputes it from the live
    /// database; a mismatch is drift and stops the apply.
    pub checksum: String,

    /// The target database's default collation when the plan was computed,
    /// where the engine has column collations (#1175). A column the plan
    /// creates or alters with no collation takes whatever the default is when
    /// the statement runs, and the read-back reads that as no collation
    /// again, so a default changed since planning is invisible to the
    /// checksum above whenever no managed character column sits under it.
    /// `apply` refuses before the first statement unless it is unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub database_collation: Option<String>,

    /// The target's session time zone when the plan was computed, where the
    /// engine has one (DEC-1916.1). Every offset-less `timestamptz` and
    /// `timetz` the plan writes is read in it, and the statements are pinned
    /// to it; a zone changed since planning would store each of them at
    /// another instant with no statement looking different. `apply` refuses
    /// before the first statement unless it is unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time_zone: Option<SessionZone>,
}

/// A plan as written to disk by `pbps plan --out`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SavedPlan {
    /// Declared cross-database assumptions and their plan-time comparison.
    /// Apply binds managed SQL normally and never re-reads these objects.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub dependencies: crate::dependency::PlannedDependencies,
    pub version: u32,

    /// The format identity of the build that wrote this plan (DEC-2412.2): what tells
    /// two development builds with the same `version` apart. Set only by
    /// [`SavedPlan::stamp`], and covered by the plan checksum like every field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub format_fingerprint: Option<String>,

    pub origin: PlanOrigin,

    /// Required even for ordinary plans. A missing resolver contract is not
    /// interpreted as absence of resolver requirements.
    pub analysis: crate::resolver::PlanAnalysis,

    /// How this plan is to be executed.
    ///
    /// It is a value in the file, not a flag at apply time, for the same reason
    /// [`PlanOrigin`] is: what the deployment gate approved has to be what
    /// runs. `apply` refuses a mismatch between the file and the flag rather
    /// than silently doing whichever the operator typed.
    ///
    /// Defaulted on read so that the field can be omitted from a transactional
    /// plan; a file old enough to predate it is refused by the version check
    /// instead, since an old *reader* is the dangerous direction.
    #[serde(default)]
    pub mode: PlanMode,

    /// The dialect the SQL was emitted for. A plan computed for one engine and
    /// applied to another is nonsense that the file should be able to catch.
    pub dialect: String,

    /// `YYYY-MM-DDTHH:MM:SSZ`. For the human reading the plan, not for any
    /// decision the tool makes — staleness is caught by the checksum, which is
    /// the only honest test.
    pub created_at: crate::Text,

    /// The commit the declarations came from, when the tool is run inside a
    /// checkout. Carried into the ledger, which is where an audit looks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git_sha: Option<crate::Text>,

    pub baseline: PlanBaseline,

    pub changes: ChangeSet,

    /// The explicit ordering edges after this plan.
    ///
    /// These remain annotations rather than schema state: they do not
    /// participate in drift comparison. They travel with the artifact and the
    /// ledger so a later connected plan can order drops for modules whose
    /// declaration file has disappeared.
    ///
    /// Omitted when empty and read as empty when absent, like the other
    /// collections of this plan (DEC-2469.7). An absent field and an empty
    /// list are one plan, so the checksum cannot pin a plan the approver saw
    /// differently. The state snapshot differs on purpose: it always writes
    /// the field and refuses a current row without it.
    #[serde(default, skip_serializing_if = "ObjectEdges::is_empty")]
    pub object_deps: ObjectEdges,

    /// The identity mapping the environment has **after** this plan.
    ///
    /// Carried so that `apply` needs nothing but the plan file: the state it
    /// records afterwards has to pair the new schema with the new mapping, and
    /// reusing the baseline's mapping would record a rename as never having
    /// happened. State and identity travel together everywhere else in this
    /// tool (see [`crate::StateSnapshot`]), and an applyable artifact that left
    /// half of it behind would be an artifact that has to be applied from a
    /// checkout — which is exactly what an air-gapped host does not have.
    pub ids: IdsFile,

    /// The tables whose rows are under management **after** this plan, with
    /// their mode and declared keys (ADR-0004).
    ///
    /// Carried for the same reason `ids` is: the state `apply` records is the
    /// database read back, and reading rows back needs a scope — which of a
    /// table's rows are declared is not a fact the database holds. It is the
    /// declarations' scope at plan time, so `apply` needs no checkout.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub data: crate::data::DataScopes,

    /// The PostgreSQL routines this plan was approved beside, pinned against
    /// replacement until it has run (DEC-319.1).
    ///
    /// `None` means the pin set was *empty* at plan time: every routine was
    /// managed or held only by superusers. It does not mean "unchecked".
    /// `apply` still recomputes the set, and a routine that has joined it
    /// since is a change like any other.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub routine_pins: Option<RoutinePins>,

    /// Existing user-defined types required by this plan (DEC-1523.3).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub type_pins: Vec<TypePin>,
    /// Declared type evidence follows identity through renames (DEC-1635.4).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub declared_type_pins: Vec<DeclaredTypePin>,
    /// The operator classes a package provides that this plan's indexes name
    /// (DEC-2447.14). A plan with none serialises as before.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub provider_pins: Vec<ProviderPin>,
    /// The packages this plan installs, each with the member closure the
    /// rehearsal read. The apply vets what the engine holds after the
    /// statement against it and rolls back on any difference (DEC-2447.6).
    /// Omitted when empty, so a plan with no create keeps its bytes.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extension_pins: Vec<ExtensionPin>,
    /// The packages this plan drops, each with the manifest the target held
    /// when it was planned and the objects outside the package that the drop
    /// was accepted to delete (DEC-2447.8). The apply re-reads both before the
    /// statement and refuses on any difference. Omitted when empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extension_drops: Vec<ExtensionDropPin>,
    /// The packages this plan updates, each with the manifest the target held
    /// when it was planned, the one the rehearsal read after the update, and
    /// the version path the engine reported (DEC-2447.10). The apply re-reads
    /// before and after the statement and rolls back on any difference.
    /// Omitted when empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extension_changes: Vec<ExtensionChangePin>,

    /// Review and pin user-written roots on referenced types' potential input paths.
    /// Omit false to preserve historical bytes; true remains checksum-pinned.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pin_type_routines: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub type_routines: Vec<TypeRoutine>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub type_routine_pins: Option<RoutinePins>,

    /// The project roles trusted when the input-path gate admitted this plan.
    #[serde(default, skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    pub trusted_roles: std::collections::BTreeSet<crate::RoleName>,

    /// How the plan was rehearsed on a scratch engine, or that the operator
    /// turned it off (#2379). Absent when no scratch entry was configured, so
    /// plans written without one keep their bytes and the version stands: an
    /// older reader refuses the field through `deny_unknown_fields`, the safe
    /// direction (DEC-2379.1). `apply` displays it and never rehearses again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rehearsal: Option<crate::Rehearsal>,

    /// The reviewed assertions that passed against the target while this plan
    /// was computed (#2401, DEC-2401.4), in the order they were given.
    ///
    /// An observation, not a guarantee: nothing user-supplied runs at `apply`,
    /// so a row added after `plan` is not caught there. Omitted when none was
    /// asked for, so plans written without `--assert` keep their bytes and the
    /// version stands; an older reader refuses the field through
    /// `deny_unknown_fields`, the safe direction (DEC-2379.1). A failing
    /// assertion writes no plan, so there is no failed outcome to record.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub target_assertions: Vec<crate::TargetAssertion>,
}

/// Complete catalog source of a reviewed input-path root (DEC-2181.2).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TypeRoutine {
    pub oid: i64,
    pub schema: String,
    pub name: String,
    pub arguments: Vec<String>,
    pub definition: String,
}

/// Definitions are pinned by the plan checksum; a new type has no before-state.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeclaredTypePin {
    pub uid: crate::Uid,
    pub name: crate::TypeRef,
    pub definition: crate::ManagedType,
    pub before: Option<DeclaredTypeBefore>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeclaredTypeBefore {
    pub name: crate::TypeRef,
    pub definition: crate::ManagedType,
}

/// One `CREATE EXTENSION` of the plan and what it was approved to bring:
/// the provider the rehearsal read from the scratch after replaying the plan.
/// The plan checksum covers it, so the manifest cannot be swapped.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ExtensionPin {
    pub uid: crate::Uid,
    pub name: crate::ObjectLocalName,
    pub definition: crate::Extension,
    pub manifest: crate::ExtensionProvider,
}

/// One `DROP EXTENSION` of the plan and what it was approved to delete: the
/// provider as the target held it, and the objects outside the package that
/// the engine would delete with it (`x` dependents) which the plan also removes.
/// Covered by the checksum, so neither can be swapped (DEC-2447.8).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ExtensionDropPin {
    pub uid: crate::Uid,
    pub name: crate::ObjectLocalName,
    pub definition: crate::Extension,
    pub manifest: crate::ExtensionProvider,
    /// The OID of every routine that was a member of the package when this was
    /// planned. Which pinned routines the drop releases is decided by these
    /// and never by how a routine prints (DEC-2447.15).
    pub routines: std::collections::BTreeSet<i64>,
    /// What the drop reaches beyond the manifest and the plan removes first.
    #[serde(default, skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    pub outside: std::collections::BTreeSet<crate::ProviderMember>,
}

/// One `ALTER EXTENSION ... UPDATE TO` of the plan and what it was approved to
/// do: the manifest the target held, the manifest the rehearsal read from the
/// scratch after running the same statement, and the chain of versions the
/// engine would apply. Covered by the checksum, so none can be swapped
/// (DEC-2447.10).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ExtensionChangePin {
    pub uid: crate::Uid,
    pub name: crate::ObjectLocalName,
    pub from: crate::Extension,
    pub to: crate::Extension,
    /// Every version from the installed one to the target, as the engine's own
    /// `pg_extension_update_paths` names them. Package files can change between
    /// the plan and the apply, so the apply compares it again.
    pub path: Vec<String>,
    pub before: crate::ExtensionProvider,
    pub after: crate::ExtensionProvider,
    /// As [`ExtensionDropPin::routines`]: what the package held before the
    /// change, which is what an update can remove.
    pub routines: std::collections::BTreeSet<i64>,
}

/// A referenced type's identity and unkeyed canonical-definition digest.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TypePin {
    pub schema: String,
    pub name: String,
    pub oid: i64,
    pub kind: String,
    pub digest: String,
    /// The package a provided base type belongs to, as the connected read saw
    /// it (DEC-2447.12). Absent for every other type, so those pins keep their
    /// bytes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<TypeProvider>,
}

/// What kind of provider-owned object a [`ProviderPin`] pins. A type keeps its
/// own [`TypePin`] (its shape is part of the saved plan and does not move);
/// these are the kinds that arrive with it (DEC-2447.13, DEC-2447.14).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ProviderKind {
    Class,
    Operator,
}

/// A provider-owned object that is not a type, identified by schema and name,
/// with a digest of what it does and the package that owns it (DEC-2447.14).
/// An operator class is `(method, schema, name)` in the engine; its method is
/// in `method`, and the digest holds what the class can do (its family's
/// operators and support functions), so an update that adds members moves it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProviderPin {
    pub kind: ProviderKind,
    pub schema: String,
    pub name: String,
    /// The access method of a class (`gin`); empty for a kind with none.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub method: String,
    pub oid: i64,
    pub digest: String,
    /// A placeholder for an object of a package this plan creates or moves:
    /// nothing to read, and the sealed manifest must list it after the
    /// rehearsal (DEC-2447.12).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub planned: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<TypeProvider>,
}

/// The package a [`TypePin`]'s type is a member of, and the version it was at.
/// A plan approved over one version does not apply over another: the type's
/// digest holds the support functions, and this names the package for the
/// message and for the check that the project still manages it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TypeProvider {
    pub extension: String,
    pub version: String,
    /// The schema the type is in once this plan's move of the package has run,
    /// when it moves it (DEC-2447.12). The type keeps its OID through the move,
    /// so the checks that read it again look under this name too.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub moved_to: Option<String>,
}

/// The routines a plan pins, one keyed digest each (DEC-319.1, DEC-2333.1).
///
/// Each digest is an HMAC under the environment's fingerprint key over one
/// routine as the catalog holds it. The key is not in the file (DEC-952.1), and
/// without it a digest tests no guess about a body.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RoutinePins {
    /// The identifier of the key the digests were made under. `apply` under
    /// another key refuses with a replan remedy rather than reporting every
    /// routine as changed.
    pub key_id: String,
    /// `server_version_num` at plan time. Another release renders the same
    /// catalog row differently, so a mismatch refuses before any digest does.
    pub server_version: String,
    /// One entry per routine, keyed by `pg_proc.oid`: the OID survives an
    /// approved rename of the routine's schema or of a type in its argument
    /// list, which a signature does not (DEC-2333.1).
    pub routines: BTreeMap<i64, RoutinePin>,
}

/// One pinned routine.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RoutinePin {
    /// The routine's schema-qualified name and argument types at plan time.
    /// For messages only: it is what lets a refusal name a routine that is
    /// gone now.
    pub signature: String,
    /// Hex HMAC-SHA256.
    pub digest: String,
}

impl SavedPlan {
    pub fn new(
        origin: PlanOrigin,
        dialect: impl Into<String>,
        created_at: impl Into<crate::Text>,
        baseline: PlanBaseline,
        changes: ChangeSet,
        ids: IdsFile,
    ) -> Self {
        let mut plan = Self {
            dependencies: BTreeMap::new(),
            version: 0,
            format_fingerprint: None,
            origin,
            analysis: crate::resolver::PlanAnalysis::Ordinary,
            mode: PlanMode::Transactional,
            dialect: dialect.into(),
            created_at: created_at.into(),
            git_sha: None,
            baseline,
            changes,
            object_deps: ObjectEdges::default(),
            ids,
            data: BTreeMap::new(),
            routine_pins: None,
            type_pins: Vec::new(),
            declared_type_pins: Vec::new(),
            provider_pins: Vec::new(),
            extension_pins: Vec::new(),
            extension_drops: Vec::new(),
            extension_changes: Vec::new(),
            pin_type_routines: false,
            type_routines: Vec::new(),
            type_routine_pins: None,
            trusted_roles: Default::default(),
            rehearsal: None,
            target_assertions: Vec::new(),
        };
        plan.stamp();
        plan
    }

    /// Records this build's format number and fingerprint together.
    ///
    /// The one place either is written, so a number can never be set without
    /// the fingerprint that goes with it (DEC-2412.2).
    pub fn stamp(&mut self) {
        self.version = CURRENT_VERSION;
        self.format_fingerprint = Some(format_identity().to_owned());
    }

    /// Refuses a plan at this build's number that another build wrote. Asked of
    /// a plan already parsed; [`crate::format::Format::check_raw`] asks it of the
    /// text before the strict parse.
    pub fn check_build(&self) -> Result<(), crate::format::ForeignBuild> {
        crate::format::PLAN.check(self.version, self.format_fingerprint.as_deref())
    }

    /// A plan as a build at `version` wrote it, for a test that compares it with
    /// bytes captured then. Such a build recorded no fingerprint.
    #[doc(hidden)]
    pub fn as_written_at(mut self, version: u32) -> Self {
        self.version = version;
        self.format_fingerprint = None;
        self
    }

    /// Attach already sealed evidence without permitting an offline or staged
    /// artifact to acquire resolver provenance.
    pub fn with_resolution(
        mut self,
        evidence: crate::resolver::ResolverEvidence,
    ) -> Result<Self, crate::resolver::EvidenceError> {
        if self.origin != PlanOrigin::Database || self.mode != PlanMode::Transactional {
            return Err(crate::resolver::EvidenceError::Incomplete);
        }
        evidence.validate(&self.changes)?;
        self.origin = PlanOrigin::ResolvedDatabase;
        self.analysis = crate::resolver::PlanAnalysis::Resolved(Box::new(evidence));
        Ok(self)
    }

    pub fn validate_analysis(&self) -> Result<(), crate::resolver::EvidenceError> {
        use crate::resolver::{EvidenceError, PlanAnalysis};
        if self.rehearsal.as_ref().is_some_and(|r| !r.is_complete()) {
            return Err(EvidenceError::Incomplete);
        }
        // A record naming no file or no content hash observed nothing.
        if self.target_assertions.iter().any(|a| !a.is_complete()) {
            return Err(EvidenceError::Incomplete);
        }
        match (&self.analysis, self.origin, self.mode) {
            (PlanAnalysis::Ordinary, PlanOrigin::Database | PlanOrigin::Preview, _) => Ok(()),
            (
                PlanAnalysis::Resolved(evidence),
                PlanOrigin::ResolvedDatabase,
                PlanMode::Transactional,
            ) => evidence.validate(&self.changes),
            // Evidence describes one transaction, which a staged run is not;
            // named, since the remedy is the mode (#616).
            (PlanAnalysis::Resolved(_), PlanOrigin::ResolvedDatabase, PlanMode::Staged) => {
                Err(EvidenceError::Staged)
            }
            _ => Err(EvidenceError::Incomplete),
        }
    }

    /// Untrusted wire fingerprint for admission and attempt identity. This
    /// is not permission to emit, save or apply a plan (DEC-1959.5).
    /// ```compile_fail
    /// fn unchecked(plan: &pbps_model::SavedPlan) { let _ = plan.checksum(); }
    /// ```
    pub fn wire_fingerprint(&self) -> String {
        wire_fingerprint(self)
    }

    pub fn staged(mut self) -> Self {
        self.mode = PlanMode::Staged;
        self
    }
}

/// The fingerprint of an environment's state.
///
/// Both halves go in. The schema alone is not enough: a plan is computed with a
/// particular identity mapping, and applying it against an environment whose
/// mapping has moved on would resolve a rename against the wrong column. State
/// and identity travel together everywhere else in this tool (see
/// [`crate::StateSnapshot`]), and they travel together here.
///
/// Determinism comes from the model's collections being `BTreeMap` / `BTreeSet`.
/// Without that, this function would return a different answer for the same
/// database on every run and the drift check would be a coin flip.
///
/// The one exception is `Table::columns`, an `IndexMap` whose order is the
/// column layout of `CREATE TABLE`; it is sorted by name here, and only here,
/// so that this answers the same question `Schema`'s own `==` answers
/// (DECISIONS 238). Serialized in declaration order it did not: a column
/// dropped and re-added by hand comes back last, and the differ — which
/// compares with `==`, and so ignores order — reported no changes while this
/// checksum said the environment had moved. `verify` then named the drift and
/// listed nothing that drifted, and `plan --db` refused with no forward path
/// but a re-baseline. The order itself is still recorded in `state_json` and
/// still decides what `CREATE TABLE` emits from the declarations; it is only
/// not part of this fingerprint.
pub fn state_checksum(schema: &Schema, ids: &IdsFile) -> String {
    // By value, not by reference: the sort is the canonical form this hash is
    // taken over, and the caller's schema — the recorded snapshot, or the one
    // just read from the catalog — keeps the order it came in with.
    let mut canonical = schema.clone();
    // No `..`: a new kind must say here how it is hashed (#2878).
    let Schema {
        tables,
        search,
        sequences,
        // Hashed as held, with the schema serialized below.
        types: _,
        type_descriptions: _,
        extensions: _,
        modules: _,
        roles: _,
    } = &mut canonical;
    for table in tables.values_mut() {
        table.columns.sort_unstable_keys();
    }
    // Only the text search objects an identity names are the project's (DEC-2728.2): a
    // change to one after a plan was approved is drift, and one that only the database
    // holds is not, as an unmanaged type or package is not. The sets are those of `ids`,
    // so a state that recorded no search identity (every one made before they were
    // managed) hashes as it did when they were all left out (DEC-2728.1).
    let managed: std::collections::BTreeSet<_> = ids.search.values().collect();
    search.retain(|name, _| managed.contains(name));
    // Standalone sequences (DEC-2721.1): until they take identities, one the database holds
    // that the recorded state does not is not drift, and what a sequence holds beyond its
    // declaration (the counter) is in no checksum at all.
    sequences.clear();
    #[derive(serde::Serialize)]
    struct Fingerprint<'a> {
        schema: &'a Schema,
        ids: &'a IdsFile,
    }
    digest_of(&Fingerprint {
        schema: &canonical,
        ids,
    })
}

/// [`state_checksum`] of the state as a drift check compares it: without the comments of
/// tables and columns (#2729). A comment is reconciled when a plan is made and held for the
/// ones the plan writes; one nothing declares is not this tool's to call drift. Every
/// comparison of a database with a recorded state or a plan's baseline uses this; the
/// approvals that pin what a declaration says (a rebuild's) use [`state_checksum`].
pub fn drift_checksum(schema: &Schema, ids: &IdsFile) -> String {
    let mut bare = schema.clone();
    bare.clear_descriptions();
    state_checksum(&bare, ids)
}

/// What a plan records as the build that wrote it (DEC-2412.2): one value that
/// folds the shape of the file with what the checksums mean.
///
/// The shape alone cannot see an algorithm that changes while the fields stay
/// (`apply` recomputes [`state_checksum`] against a plan another build wrote), so
/// the checksum of a fixed sample is part of the value. The one function every
/// writer, reader and rule test calls; nothing else computes it.
pub fn format_identity() -> &'static str {
    static CACHE: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    CACHE.get_or_init(|| {
        let (schema, ids) = checksum_sample();
        identity_of(
            crate::fingerprint::saved_plan(),
            &state_checksum(&schema, &ids),
            PLAN_RULES,
        )
    })
}

/// What `apply` trusts `plan` to have refused, as a number moved by hand
/// (DEC-3439.2).
///
/// The shape and the checksums of a saved plan can stay the same while `plan`
/// learns to refuse something that `apply` then stops checking. A plan written
/// before that refusal went through neither, and nothing computed can tell: the
/// change is in what a build promises, not in what a file holds. Folding this
/// number into the recorded identity makes such a plan another build's, refused
/// with the remedy every foreign plan gets: plan again on this build. Move it by
/// one in the pull request that removes the check `apply` made.
///
/// - 1: a row delete beside a change to the schema of what references the rows
///   (DEC-3439.1). PostgreSQL's pre-delete count no longer simulates the keys and
///   columns such a plan changes.
const PLAN_RULES: u32 = 1;

fn identity_of(shape: &str, state_checksum: &str, plan_rules: u32) -> String {
    digest_of(&(
        "shape",
        shape,
        "state_checksum",
        state_checksum,
        "plan_rules",
        plan_rules,
    ))
}

/// A fixed table whose columns are declared out of order, with its identity.
fn checksum_sample() -> (Schema, IdsFile) {
    use crate::name::TableName;
    use crate::schema::{Column, Table};
    let columns = ["id", "note", "email"]
        .map(|c| {
            (
                c.into(),
                Column::new("nvarchar(200)".parse().expect("a fixed type")),
            )
        })
        .into_iter()
        .collect();
    let table = TableName::new("dbo", "customer");
    let mut schema = Schema::default();
    schema.tables.insert(
        table.clone(),
        Table {
            columns,
            ..Default::default()
        },
    );
    let mut ids = IdsFile::default();
    ids.tables
        .insert("t_a1b2c3".parse().expect("a fixed uid"), table);
    (schema, ids)
}

/// The fingerprint of a plan, for the ledger.
///
/// The whole file is hashed, `created_at` included: two plans that differ only
/// in when they were computed are still two different artifacts, and the ledger
/// entry should name the one that actually ran.
pub fn wire_fingerprint(plan: &SavedPlan) -> String {
    digest_of(plan)
}

/// SHA-256 of a value's canonical JSON, as lowercase hex.
fn digest_of<T: serde::Serialize>(value: &T) -> String {
    // These are the model's own types, whose map keys all serialize as strings;
    // a failure here would mean the model can no longer be written to the ids
    // file or to `state_json` either, which the rest of the tool would have
    // discovered long before this line.
    let json = serde_json::to_vec(value).expect("the model always serializes to JSON");
    let mut hasher = Sha256::new();
    hasher.update(&json);
    hasher
        .finalize()
        .iter()
        .fold(String::with_capacity(64), |mut s, b| {
            use std::fmt::Write as _;
            let _ = write!(s, "{b:02x}");
            s
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::change::ColumnChange;
    use crate::change::ModuleChange;
    use crate::change::RoleChange;
    use crate::change::TableChange;
    use crate::change::{Change, PlannedChange};
    use crate::module::{Module, ModuleKind};
    use crate::name::TableName;
    use crate::schema::{Column, Table};
    use crate::types::ColumnType;
    use crate::uid::Uid;
    use indexmap::IndexMap;

    fn schema_with(ty: &str) -> Schema {
        let mut columns = IndexMap::new();
        columns.insert(
            "email".into(),
            Column::new(ty.parse::<ColumnType>().unwrap()),
        );
        let mut s = Schema::default();
        s.tables.insert(
            TableName::new("dbo", "customer"),
            Table {
                columns,
                ..Default::default()
            },
        );
        s
    }

    /// One table whose columns are declared in the order given.
    fn schema_of(columns: &[&str]) -> Schema {
        let mut map = IndexMap::new();
        for c in columns {
            map.insert(
                (*c).into(),
                Column::new("nvarchar(200)".parse::<ColumnType>().unwrap()),
            );
        }
        let mut s = Schema::default();
        s.tables.insert(
            TableName::new("dbo", "customer"),
            Table {
                columns: map,
                ..Default::default()
            },
        );
        s
    }

    fn ids_with(uid: &str) -> IdsFile {
        let mut ids = IdsFile::default();
        ids.tables.insert(
            uid.parse::<Uid>().unwrap(),
            TableName::new("dbo", "customer"),
        );
        ids
    }

    fn plan_over(cs: ChangeSet) -> SavedPlan {
        SavedPlan::new(
            PlanOrigin::Database,
            "mssql",
            "2026-08-31T09:00:00Z",
            PlanBaseline {
                time_zone: None,
                description: "prod as queried".into(),
                checksum: state_checksum(&schema_with("nvarchar(255)"), &IdsFile::default()),
                database_collation: None,
            },
            cs,
            ids_with("t_a1b2c3"),
        )
    }

    #[test]
    fn a_checksum_is_sixty_four_hex_characters() {
        let sum = state_checksum(&Schema::default(), &IdsFile::default());
        assert_eq!(sum.len(), 64, "{sum}");
        assert!(sum.chars().all(|c| c.is_ascii_hexdigit()), "{sum}");
    }

    /// The whole drift check rests on this: the same state must hash the same
    /// way every time, or `apply` would refuse plans at random.
    #[test]
    fn the_same_state_always_hashes_the_same_way() {
        let a = state_checksum(&schema_with("nvarchar(255)"), &ids_with("t_a1b2c3"));
        let b = state_checksum(&schema_with("nvarchar(255)"), &ids_with("t_a1b2c3"));
        assert_eq!(a, b);
    }

    #[test]
    fn a_changed_schema_changes_the_checksum() {
        let a = state_checksum(&schema_with("nvarchar(255)"), &IdsFile::default());
        let b = state_checksum(&schema_with("nvarchar(100)"), &IdsFile::default());
        assert_ne!(a, b);
    }

    /// Only a text search object an identity names is part of the state (DEC-2728.1,
    /// DEC-2728.2). One the database holds that no identity names does not move the checksum,
    /// so a state recorded before the objects were managed hashes as it always did; a managed
    /// one does, and so does a change to its definition, which is what lets apply refuse a
    /// plan approved against another definition. A change to anything else still moves it.
    #[test]
    fn only_an_identity_managed_text_search_object_moves_the_state_checksum() {
        use crate::{SearchKind, SearchObject, SearchRef};
        let bare = schema_with("nvarchar(255)");
        let name = SearchRef::new(SearchKind::Dictionary, "app.d".parse().unwrap());
        let dictionary = |template: &str| SearchObject::Dictionary {
            template: template.parse().unwrap(),
            options: Default::default(),
        };
        let mut with_search = bare.clone();
        with_search
            .search
            .insert(name.clone(), dictionary("pg_catalog.simple"));
        let unmanaged = IdsFile::default();
        assert_eq!(
            state_checksum(&bare, &unmanaged),
            state_checksum(&with_search, &unmanaged),
            "no identity names it"
        );
        let mut managed = IdsFile::default();
        managed
            .search
            .insert(Uid::generate(crate::UidKind::Search), name.clone());
        assert_ne!(
            state_checksum(&bare, &managed),
            state_checksum(&with_search, &managed),
            "an identity names it"
        );
        let mut changed = with_search.clone();
        changed
            .search
            .insert(name, dictionary("pg_catalog.synonym"));
        assert_ne!(
            state_checksum(&with_search, &managed),
            state_checksum(&changed, &managed),
            "a managed definition that changed is drift"
        );
        assert_eq!(
            state_checksum(&with_search, &unmanaged),
            state_checksum(&changed, &unmanaged),
            "an unmanaged one that changed is not"
        );
        // Negative: a column change under the same objects still moves it.
        assert_ne!(
            state_checksum(&schema_with("nvarchar(100)"), &managed),
            state_checksum(&with_search, &managed)
        );
    }

    /// A comment is not drift (#2729, DEC-2729.1): [`drift_checksum`] ignores a table's and a
    /// column's, so a database with one nobody declared is the recorded state. Negatives: the
    /// pinning [`state_checksum`] does see it (a rebuild's approval depends on the declared
    /// description), and a change to the schema itself still moves the drift checksum.
    #[test]
    fn comments_do_not_move_the_drift_checksum_and_a_column_change_still_does() {
        let bare = schema_with("nvarchar(255)");
        let mut described = bare.clone();
        let table = described.tables.values_mut().next().unwrap();
        table.description = Some("a table".into());
        table.columns.values_mut().next().unwrap().description = Some("a column".into());
        let ids = IdsFile::default();
        assert_eq!(
            drift_checksum(&bare, &ids),
            drift_checksum(&described, &ids)
        );
        assert_ne!(
            state_checksum(&bare, &ids),
            state_checksum(&described, &ids)
        );
        assert_ne!(
            drift_checksum(&schema_with("nvarchar(100)"), &ids),
            drift_checksum(&described, &ids)
        );
    }

    /// The two rules that answer "has this environment moved" must answer it
    /// the same way. `Schema`'s `==` ignores column order; a fingerprint that
    /// did not made a hand-made drop-and-re-add of one column — which comes
    /// back last — into drift the differ could not name and no plan could
    /// resolve (DECISIONS 238).
    /// A standalone sequence does not move the state checksum (DEC-2721.1), for the reason
    /// text search objects do not: until it has an identity, the sequences a database holds
    /// are not the recorded state's to answer for, and a database with some would read as
    /// drifted. A change to anything else still does.
    #[test]
    fn sequences_do_not_move_the_state_checksum_and_a_table_still_does() {
        let bare = schema_with("nvarchar(255)");
        let mut with_sequence = bare.clone();
        with_sequence.sequences.insert(
            "app.order_no".parse().unwrap(),
            crate::Sequence {
                ty: crate::ColumnType::simple("bigint"),
                start: 1,
                increment: 1,
                options: Default::default(),
            },
        );
        let ids = IdsFile::default();
        assert_eq!(
            state_checksum(&bare, &ids),
            state_checksum(&with_sequence, &ids)
        );
        // Negative: a column change under the same sequence still moves it.
        assert_ne!(
            state_checksum(&schema_with("nvarchar(100)"), &ids),
            state_checksum(&with_sequence, &ids)
        );
    }

    #[test]
    fn column_order_does_not_change_the_state_checksum() {
        let ids = ids_with("t_a1b2c3");
        let one = schema_of(&["id", "note", "email"]);
        let other = schema_of(&["id", "email", "note"]);
        assert_eq!(one, other, "equality already ignores column order");
        assert_eq!(state_checksum(&one, &ids), state_checksum(&other, &ids));
    }

    fn plan_for_identity() -> SavedPlan {
        SavedPlan::new(
            PlanOrigin::Database,
            "postgres",
            "2026-10-29T00:00:00Z",
            PlanBaseline {
                time_zone: None,
                description: "d".into(),
                checksum: "c".into(),
                database_collation: None,
            },
            ChangeSet::default(),
            IdsFile::default(),
        )
    }

    /// A saved plan is the one artifact carrying a fingerprint *written* by one
    /// build and *recomputed* by another: `apply` compares `baseline.checksum`
    /// against what it computes from the live database. So what a plan records
    /// folds in the checksum of a fixed sample, and an algorithm that changes
    /// while the shape stays moves the identity too (DEC-2412.2). Nothing is
    /// pinned as a literal.
    /// A plan written by a build that refused less is another build's, though
    /// its shape and checksums are this build's: `apply` no longer checks what
    /// `plan` now refuses (DEC-3439.2).
    #[test]
    fn a_plan_written_under_other_plan_rules_is_another_builds() {
        let (schema, ids) = checksum_sample();
        let checksum = state_checksum(&schema, &ids);
        let shape = crate::fingerprint::saved_plan();
        let earlier = identity_of(shape, &checksum, PLAN_RULES - 1);
        assert_ne!(earlier, format_identity());
        let error = crate::format::PLAN
            .check(CURRENT_VERSION, Some(&earlier))
            .expect_err("a plan under the earlier rules is refused");
        assert!(error.to_string().contains(&earlier[..12]), "{error}");
        // Negative: the same rules are the same build.
        assert_eq!(identity_of(shape, &checksum, PLAN_RULES), format_identity());
        assert!(
            crate::format::PLAN
                .check(CURRENT_VERSION, Some(format_identity()))
                .is_ok()
        );
    }

    #[test]
    fn the_recorded_identity_folds_in_the_state_checksum_of_the_fixed_sample() {
        let (schema, ids) = checksum_sample();
        let checksum = state_checksum(&schema, &ids);
        assert_eq!(
            format_identity(),
            identity_of(crate::fingerprint::saved_plan(), &checksum, PLAN_RULES)
        );
        assert_ne!(format_identity(), crate::fingerprint::saved_plan());
        // Negative: the same shape under another checksum, or the same checksum
        // under another shape, is another identity.
        assert_ne!(
            identity_of(crate::fingerprint::saved_plan(), "another", PLAN_RULES),
            format_identity()
        );
        assert_ne!(
            identity_of("another", &checksum, PLAN_RULES),
            format_identity()
        );
        // The sample is declared out of order, so a checksum that stopped
        // sorting columns would move the identity.
        let reordered = schema_of(&["email", "note", "id"]);
        assert_eq!(state_checksum(&reordered, &ids), checksum);
    }

    #[test]
    fn a_new_plan_records_this_builds_number_and_identity_together() {
        let plan = plan_for_identity();
        assert_eq!(plan.version, CURRENT_VERSION);
        assert_eq!(plan.format_fingerprint.as_deref(), Some(format_identity()));
        assert_eq!(plan.check_build(), Ok(()));
        // Directly after the version, so a reader of the file sees them together.
        let text = serde_json::to_string(&plan).unwrap();
        assert!(
            text.starts_with(&format!(
                r#"{{"version":{CURRENT_VERSION},"format_fingerprint":""#
            )),
            "{text}"
        );
    }

    #[test]
    fn a_stamp_replaces_another_builds_value() {
        let mut plan = plan_for_identity();
        plan.version = 1;
        plan.format_fingerprint = Some("0".repeat(64));
        assert!(
            plan.check_build().is_ok(),
            "an older number is not judged by it"
        );
        plan.stamp();
        assert_eq!(
            (plan.version, plan.format_fingerprint.as_deref()),
            (CURRENT_VERSION, Some(format_identity()))
        );
    }

    /// The approver's checksum names the build that wrote the plan, so a plan
    /// re-stamped by hand is not the artifact that was approved.
    #[test]
    fn the_fingerprint_is_inside_the_plan_checksum() {
        let plan = plan_for_identity();
        let mut other = plan.clone();
        other.format_fingerprint = Some("0".repeat(64));
        assert_ne!(plan.wire_fingerprint(), other.wire_fingerprint());
    }

    #[test]
    fn a_plan_at_this_number_with_another_or_no_fingerprint_fails_the_build_check() {
        let mut plan = plan_for_identity();
        plan.format_fingerprint = Some("0".repeat(64));
        assert!(plan.check_build().is_err());
        plan.format_fingerprint = None;
        assert!(
            plan.check_build()
                .unwrap_err()
                .to_string()
                .contains("no fingerprint recorded")
        );
        // As an older build wrote it: no field, and not refused by this check.
        let old = plan.as_written_at(CURRENT_VERSION - 1);
        assert_eq!(old.check_build(), Ok(()));
        assert!(
            !serde_json::to_string(&old)
                .unwrap()
                .contains("format_fingerprint")
        );
    }

    #[test]
    fn the_plan_version_follows_the_increment_rule() {
        let released = crate::format::released().map(|r| &r.plan);
        assert_eq!(
            crate::format::check_increment("plan", CURRENT_VERSION, format_identity(), released),
            Ok(())
        );
    }

    /// `None` is written as no field at all, and a plan carrying pins reads
    /// back with them, digests and key id intact: the checksum covers them
    /// only if they survive the file.
    #[test]
    fn routine_pins_survive_the_plan_file_and_change_its_checksum() {
        let plan = SavedPlan::new(
            PlanOrigin::Database,
            "postgres",
            "2026-09-25T00:00:00Z",
            PlanBaseline {
                time_zone: None,
                description: "d".into(),
                checksum: "c".into(),
                database_collation: None,
            },
            ChangeSet::default(),
            IdsFile::default(),
        );
        let unpinned = serde_json::to_string(&plan).unwrap();
        assert!(!unpinned.contains("routine_pins"));
        let mut pinned = plan.clone();
        pinned.routine_pins = Some(RoutinePins {
            key_id: "0011223344556677".into(),
            server_version: "180006".into(),
            routines: [(
                16400,
                RoutinePin {
                    signature: "ext.helper(integer)".into(),
                    digest: "ab".repeat(32),
                },
            )]
            .into(),
        });
        let text = serde_json::to_string(&pinned).unwrap();
        assert_eq!(serde_json::from_str::<SavedPlan>(&text).unwrap(), pinned);
        assert_ne!(plan.wire_fingerprint(), pinned.wire_fingerprint());
        let mut other = pinned.clone();
        other
            .routine_pins
            .as_mut()
            .unwrap()
            .routines
            .get_mut(&16400)
            .unwrap()
            .digest = "cd".repeat(32);
        assert_ne!(pinned.wire_fingerprint(), other.wire_fingerprint());
        // An unknown field in a pin is a broken file, not an ignorable extra.
        let tampered = text.replace("\"signature\":", "\"extra\":true,\"signature\":");
        assert!(serde_json::from_str::<SavedPlan>(&tampered).is_err());
    }

    /// Sorting the keys must not sort away a difference. The same three
    /// columns under a fourth name, and one column fewer, are both changes the
    /// checksum has to keep seeing.
    #[test]
    fn a_renamed_or_dropped_column_still_changes_the_state_checksum() {
        let ids = ids_with("t_a1b2c3");
        let base = state_checksum(&schema_of(&["id", "note", "email"]), &ids);
        assert_ne!(
            base,
            state_checksum(&schema_of(&["id", "notes", "email"]), &ids),
            "a renamed column"
        );
        assert_ne!(
            base,
            state_checksum(&schema_of(&["id", "note"]), &ids),
            "a dropped column"
        );
    }

    /// The plan is the other artifact, and its checksum pins the SQL that will
    /// run: `CREATE TABLE` emits the columns in the order the table carries
    /// them, so two plans that would emit two different statements must stay
    /// two different plans.
    #[test]
    fn column_order_still_changes_a_plans_own_checksum() {
        let created = |order: &[&str]| {
            plan_over(ChangeSet {
                changes: vec![PlannedChange::new(Change::Table(
                    TableChange::CreateTable {
                        uid: "t_a1b2c3".parse().unwrap(),
                        name: TableName::new("dbo", "customer"),
                        table: Box::new(
                            schema_of(order)
                                .tables
                                .remove(&TableName::new("dbo", "customer"))
                                .unwrap(),
                        ),
                        beside_default: None,
                        moves_at_most: None,
                    },
                ))],
            })
            .wire_fingerprint()
        };
        assert_ne!(created(&["id", "note"]), created(&["note", "id"]));
    }

    /// A rename recorded in the ids file with no schema change still moves the
    /// environment on. Hashing only the schema would let a plan computed before
    /// it be applied after — resolving the rename against the wrong column.
    #[test]
    fn a_changed_identity_changes_the_checksum() {
        let schema = schema_with("nvarchar(255)");
        assert_ne!(
            state_checksum(&schema, &ids_with("t_a1b2c3")),
            state_checksum(&schema, &ids_with("t_z9y8x7")),
        );
    }

    #[test]
    fn a_changed_plan_changes_its_checksum() {
        let empty = plan_over(ChangeSet::default());
        let one = plan_over(ChangeSet {
            changes: vec![PlannedChange::new(Change::Table(TableChange::DropTable {
                uid: "t_a1b2c3".parse().unwrap(),
                name: TableName::new("dbo", "customer"),
                detach_from: None,
            }))],
        });
        assert_ne!(empty.wire_fingerprint(), one.wire_fingerprint());
        assert_eq!(
            empty.wire_fingerprint(),
            plan_over(ChangeSet::default()).wire_fingerprint()
        );
    }

    /// The recorded state after an apply pairs the new schema with the new
    /// mapping. A plan that carried only the baseline's would record a rename
    /// as never having happened.
    #[test]
    fn the_plan_carries_the_identity_it_leaves_behind() {
        let plan = plan_over(ChangeSet::default());
        assert_eq!(plan.ids, ids_with("t_a1b2c3"));
        let back: SavedPlan = serde_json::from_str(&serde_json::to_string(&plan).unwrap()).unwrap();
        assert_eq!(back.ids, plan.ids);
    }

    /// Only `plan --db` produces something applyable (SPEC §7.3); a preview must
    /// never be talked into being one.
    #[test]
    fn only_a_database_plan_is_applyable() {
        assert!(PlanOrigin::Database.is_applyable());
        assert!(!PlanOrigin::Preview.is_applyable());
    }

    #[test]
    fn round_trips_through_json() {
        let plan = plan_over(ChangeSet::default());
        let back: SavedPlan = serde_json::from_str(&serde_json::to_string(&plan).unwrap()).unwrap();
        assert_eq!(plan, back);
        assert_eq!(plan.wire_fingerprint(), back.wire_fingerprint());
    }

    /// The version field exists so a later format change can be detected rather
    /// than misread.
    #[test]
    fn the_format_version_is_written() {
        // The parsed field, not a substring: a plan embeds an `IdsFile`,
        // whose own `version` would answer a `contains` the day the two
        // constants meet.
        let json: serde_json::Value =
            serde_json::to_value(plan_over(ChangeSet::default())).unwrap();
        assert_eq!(
            json["version"],
            serde_json::json!(CURRENT_VERSION),
            "{json}"
        );
        assert_eq!(json["origin"], serde_json::json!("database"), "{json}");
    }

    #[test]
    fn unknown_scope_and_finding_fields_in_saved_plans_are_refused() {
        let mut plan = plan_over(ChangeSet {
            changes: vec![PlannedChange::new(Change::Role(RoleChange::CreateRole {
                name: "app_reader".into(),
                uid: "r_a1b2c3".parse().unwrap(),
            }))],
        });
        plan.data.insert(
            TableName::new("dbo", "customer"),
            crate::DataScope {
                mode: crate::DataMode::Ensure,
                keys: [crate::RowKey("1".into())].into_iter().collect(),
            },
        );
        plan.changes.changes[0].findings.push(crate::Finding::new(
            "naming.role",
            crate::Severity::Warning,
            "example",
            Some("role app_reader".into()),
        ));
        let json = serde_json::to_value(&plan).unwrap();
        assert_eq!(
            serde_json::from_value::<SavedPlan>(json.clone()).unwrap(),
            plan
        );
        for (pointer, field) in [
            ("/data/dbo.customer", "kyes"),
            ("/changes/changes/0/findings/0", "subjet"),
        ] {
            let mut malformed = json.clone();
            malformed.pointer_mut(pointer).unwrap()[field] = serde_json::json!({});
            let error = serde_json::from_value::<SavedPlan>(malformed)
                .unwrap_err()
                .to_string();
            assert!(
                error.contains(&format!("unknown field `{field}`")),
                "{error}"
            );
        }
    }

    #[test]
    fn unknown_plan_fields_are_refused() {
        let mut json = serde_json::to_value(plan_over(ChangeSet::default())).unwrap();
        json["approved"] = serde_json::Value::Bool(true);
        assert!(serde_json::from_value::<SavedPlan>(json).is_err());
    }

    #[test]
    fn unknown_change_fields_are_refused() {
        let mut json = serde_json::to_value(plan_over(ChangeSet {
            changes: vec![PlannedChange::new(Change::Table(TableChange::DropTable {
                uid: "t_a1b2c3".parse().unwrap(),
                name: TableName::new("dbo", "customer"),
                detach_from: None,
            }))],
        }))
        .unwrap();
        json["changes"]["changes"][0]["approved"] = serde_json::Value::Bool(true);
        assert!(serde_json::from_value::<SavedPlan>(json).is_err());
    }

    /// A comment's target decides which object a `COMMENT ON` names, so a
    /// misspelled field of it dropped before hashing would leave the reviewed
    /// checksum standing for a plan other than the file (SPEC 7.5).
    #[test]
    fn unknown_fields_in_a_comments_target_are_refused() {
        use crate::{CommentTarget, CommentedConstraint, TablePropertyChange};
        let uid = || "t_a1b2c3".parse::<crate::Uid>().unwrap();
        let table = || TableName::new("app", "customer");
        let constraint = |constraint| CommentTarget::Constraint {
            uid: uid(),
            table: table(),
            constraint,
        };
        let targets = [
            CommentTarget::Table {
                uid: uid(),
                table: table(),
            },
            CommentTarget::Column {
                uid: "c_a1b2c3".parse().unwrap(),
                column: table().column("score"),
            },
            CommentTarget::Index {
                uid: uid(),
                table: table(),
                name: "ix".into(),
            },
            constraint(CommentedConstraint::PrimaryKey { name: None }),
            constraint(CommentedConstraint::PrimaryKey {
                name: Some("pk".into()),
            }),
            constraint(CommentedConstraint::Unique { name: "uq".into() }),
            constraint(CommentedConstraint::ForeignKey { name: "fk".into() }),
            constraint(CommentedConstraint::Check { name: "ck".into() }),
            constraint(CommentedConstraint::Exclusion { name: "ex".into() }),
        ];

        let mut accepted = Vec::new();
        for target in targets {
            let wire = serde_json::to_value(plan_over(ChangeSet {
                changes: vec![PlannedChange::new(Change::TableProperty(
                    TablePropertyChange::SetComment {
                        target: target.clone(),
                        text: Some("said".into()),
                    },
                ))],
            }))
            .unwrap();
            // The plan as written decodes, so a refusal below is the stray field's.
            serde_json::from_value::<SavedPlan>(wire.clone()).unwrap();

            let mut stray = wire.clone();
            stray["changes"]["changes"][0]["target"]["naem"] = serde_json::json!("x");
            if serde_json::from_value::<SavedPlan>(stray).is_ok() {
                accepted.push(format!("the target of {target:?}"));
            }
            if matches!(target, CommentTarget::Constraint { .. }) {
                let mut stray = wire;
                stray["changes"]["changes"][0]["target"]["constraint"]["naem"] =
                    serde_json::json!("x");
                if serde_json::from_value::<SavedPlan>(stray).is_ok() {
                    accepted.push(format!("the constraint of {target:?}"));
                }
            }
        }
        assert!(accepted.is_empty(), "{accepted:#?}");
    }

    /// Strictness has to follow the whole artifact tree. Checking only the
    /// SavedPlan and Change envelopes would still let a typo silently disappear
    /// from the reviewed execution strategy or model payload before hashing.
    #[test]
    fn unknown_nested_plan_fields_are_refused() {
        let add_column = || {
            plan_over(ChangeSet {
                changes: vec![PlannedChange::new(Change::Column(
                    ColumnChange::AddColumn {
                        uid: "c_a1b2c3".parse().unwrap(),
                        table: TableName::new("dbo", "customer"),
                        name: "score".into(),
                        column: Box::new(Column::new("int".parse().unwrap())),
                    },
                ))],
            })
        };

        let mut column = serde_json::to_value(add_column()).unwrap();
        column["changes"]["changes"][0]["column"]["nulable"] = serde_json::Value::Bool(false);
        assert!(serde_json::from_value::<SavedPlan>(column).is_err());

        let mut strategy = serde_json::to_value(add_column()).unwrap();
        strategy["changes"]["changes"][0]["strategy"] = serde_json::json!({ "onlien": true });
        assert!(serde_json::from_value::<SavedPlan>(strategy).is_err());

        let mut table = serde_json::to_value(plan_over(ChangeSet {
            changes: vec![PlannedChange::new(Change::Table(
                TableChange::CreateTable {
                    uid: "t_a1b2c3".parse().unwrap(),
                    name: TableName::new("dbo", "customer"),
                    table: Box::new(Table::default()),
                    beside_default: None,
                    moves_at_most: None,
                },
            ))],
        }))
        .unwrap();
        table["changes"]["changes"][0]["table"]["colums"] = serde_json::json!({});
        assert!(serde_json::from_value::<SavedPlan>(table).is_err());

        let mut module = serde_json::to_value(plan_over(ChangeSet {
            changes: vec![PlannedChange::new(Change::Module(
                ModuleChange::CreateModule {
                    id: crate::ModuleId::Named(TableName::new("dbo", "active_customer")),
                    module: Box::new(Module {
                        kind: ModuleKind::View,
                        description: None,
                        definition: "SELECT 1 AS id".into(),
                        options: Default::default(),
                    }),
                },
            ))],
        }))
        .unwrap();
        module["changes"]["changes"][0]["module"]["defintion"] =
            serde_json::Value::String("SELECT 2 AS id".into());
        assert!(serde_json::from_value::<SavedPlan>(module).is_err());
    }

    /// The mode is part of the pinned artifact: a plan approved as staged must
    /// not be applyable as a transactional one, and the checksum is what makes
    /// "approved" mean anything.
    /// How a module edit reaches the engine is part of what the approver read:
    /// it is written in the plan, covered by its checksum, and never
    /// defaulted (SPEC §7.3).
    #[test]
    fn how_a_module_is_edited_is_part_of_the_approved_checksum() {
        let altering = |edit| {
            plan_over(ChangeSet {
                changes: vec![PlannedChange::new(Change::Module(
                    ModuleChange::AlterModule {
                        id: "dbo.v".parse().unwrap(),
                        module: Box::new(Module {
                            kind: ModuleKind::View,
                            description: None,
                            definition: "SELECT 1".into(),
                            options: Default::default(),
                        }),
                        edit,
                        restate: Default::default(),
                    },
                ))],
            })
        };
        let approved = altering(crate::change::ModuleEdit::Replace);
        assert_ne!(
            approved.wire_fingerprint(),
            altering(crate::change::ModuleEdit::Rebuild).wire_fingerprint()
        );
        let text = serde_json::to_string(&approved).unwrap();
        assert!(text.contains(r#","edit":"replace""#), "{text}");
        // A hand edit still reads, and is no longer the approved artifact.
        let flipped: SavedPlan =
            serde_json::from_str(&text.replace(r#""edit":"replace""#, r#""edit":"rebuild""#))
                .unwrap();
        assert_ne!(flipped.wire_fingerprint(), approved.wire_fingerprint());
        // Negative: absent and unknown are refused, never read as either.
        for bad in [
            text.replace(r#","edit":"replace""#, ""),
            text.replace(r#""edit":"replace""#, r#""edit":"in_place""#),
        ] {
            assert_ne!(bad, text);
            assert!(serde_json::from_str::<SavedPlan>(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_execution_mode_is_pinned_by_the_checksum() {
        let plain = plan_over(ChangeSet::default());
        let staged = plan_over(ChangeSet::default()).staged();
        assert_eq!(plain.mode, PlanMode::Transactional);
        assert!(staged.mode.is_staged());
        assert_ne!(plain.wire_fingerprint(), staged.wire_fingerprint());
    }

    /// Plans written before staged apply existed carry no `mode` at all, and
    /// they are transactional plans — the field must default, not fail.
    #[test]
    fn a_plan_without_a_mode_reads_as_transactional() {
        let mut json: serde_json::Value =
            serde_json::from_str(&serde_json::to_string(&plan_over(ChangeSet::default())).unwrap())
                .unwrap();
        json.as_object_mut().unwrap().remove("mode");
        let back: SavedPlan = serde_json::from_value(json).unwrap();
        assert_eq!(back.mode, PlanMode::Transactional);
    }
    #[test]
    fn reviewed_source_opt_in_and_pins_are_part_of_the_approved_checksum() {
        let mut plan = plan_over(ChangeSet::default());
        assert!(
            serde_json::to_value(&plan)
                .unwrap()
                .get("pin_type_routines")
                .is_none()
        );
        let before = plan.wire_fingerprint();
        plan.pin_type_routines = true;
        assert_eq!(
            serde_json::to_value(&plan).unwrap()["pin_type_routines"],
            true
        );
        assert_ne!(before, plan.wire_fingerprint());
        let before = plan.wire_fingerprint();
        plan.type_routines.push(TypeRoutine {
            oid: 40001,
            schema: "app".into(),
            name: "checked".into(),
            arguments: vec!["integer".into()],
            definition:
                "CREATE FUNCTION app.checked(integer) RETURNS boolean LANGUAGE sql RETURN true"
                    .into(),
        });
        assert_ne!(before, plan.wire_fingerprint());
        let before = plan.wire_fingerprint();
        plan.type_routine_pins = Some(RoutinePins {
            key_id: "key".into(),
            server_version: "180006".into(),
            routines: BTreeMap::new(),
        });
        assert_ne!(before, plan.wire_fingerprint());
        let json = serde_json::to_string(&plan).unwrap();
        assert_eq!(serde_json::from_str::<SavedPlan>(&json).unwrap(), plan);
        assert!(
            serde_json::from_str::<SavedPlan>(
                &json.replace("\"oid\":40001", "\"oid\":40001,\"unknown\":0")
            )
            .is_err()
        );
    }

    /// A type pin without a provider is written as it always was, and the
    /// provider and the schema it moves to are written only when there are
    /// some, so every plan from before keeps its bytes (DEC-2447.12).
    #[test]
    fn a_type_pin_writes_its_provider_only_when_it_has_one() {
        let pin = TypePin {
            schema: "app".into(),
            name: "mood".into(),
            oid: 1,
            kind: "enum".into(),
            digest: "ab".repeat(32),
            provider: None,
        };
        let plain = serde_json::to_string(&pin).unwrap();
        assert!(!plain.contains("provider"), "{plain}");
        assert_eq!(serde_json::from_str::<TypePin>(&plain).unwrap(), pin);
        let provided = TypePin {
            provider: Some(TypeProvider {
                extension: "citext".into(),
                version: "1.6".into(),
                moved_to: None,
            }),
            ..pin
        };
        let written = serde_json::to_string(&provided).unwrap();
        assert!(written.contains(r#""provider":{"extension":"citext","version":"1.6"}"#));
        assert!(!written.contains("moved_to"), "{written}");
        let moved = TypePin {
            provider: provided.provider.clone().map(|p| TypeProvider {
                moved_to: Some("app".into()),
                ..p
            }),
            ..provided.clone()
        };
        assert_eq!(
            serde_json::from_str::<TypePin>(&serde_json::to_string(&moved).unwrap()).unwrap(),
            moved
        );
        // Negative: an unknown field is still refused.
        let bad = written.replace("\"version\"", "\"edition\"");
        assert!(serde_json::from_str::<TypePin>(&bad).is_err());
    }

    #[test]
    fn type_pins_and_declared_trust_survive_serialization_and_change_the_approved_checksum() {
        let mut plan = plan_over(ChangeSet::default());
        let unpinned = plan.wire_fingerprint();
        plan.type_pins.push(TypePin {
            schema: "app".into(),
            name: "mood".into(),
            oid: 40000,
            kind: "enum".into(),
            digest: "ab".repeat(32),
            provider: None,
        });
        plan.trusted_roles.insert("platform_owner".into());
        let json = serde_json::to_string(&plan).unwrap();
        assert_eq!(serde_json::from_str::<SavedPlan>(&json).unwrap(), plan);
        assert_ne!(plan.wire_fingerprint(), unpinned);
        let before = plan.wire_fingerprint();
        plan.type_pins[0].oid += 1;
        assert_ne!(plan.wire_fingerprint(), before);
        let before = plan.wire_fingerprint();
        plan.trusted_roles.clear();
        assert_ne!(plan.wire_fingerprint(), before);
        assert!(
            serde_json::from_str::<SavedPlan>(
                &json.replace("\"oid\":40000", "\"oid\":40000,\"invented\":true")
            )
            .is_err()
        );
    }

    /// A provider pin is covered by the approved checksum, and a plan without
    /// one writes none of it, so it keeps its bytes; an older build rejects the
    /// field (the version moved with it, DEC-2447.14). A placeholder says so.
    #[test]
    fn provider_pins_are_checksummed_and_a_plan_without_one_keeps_its_bytes() {
        let mut plan = plan_over(ChangeSet::default());
        let bare = serde_json::to_value(&plan).unwrap();
        assert!(bare.get("provider_pins").is_none(), "{bare}");
        let unpinned = plan.wire_fingerprint();
        plan.provider_pins.push(ProviderPin {
            kind: ProviderKind::Class,
            schema: "ext".into(),
            name: "gin_trgm_ops".into(),
            method: "gin".into(),
            oid: 16500,
            digest: "ab".repeat(32),
            planned: false,
            provider: Some(TypeProvider {
                extension: "pg_trgm".into(),
                version: "1.6".into(),
                moved_to: None,
            }),
        });
        let json = serde_json::to_string(&plan).unwrap();
        assert!(!json.contains("\"planned\""), "{json}");
        assert_eq!(serde_json::from_str::<SavedPlan>(&json).unwrap(), plan);
        assert_ne!(plan.wire_fingerprint(), unpinned);
        for edit in [
            |p: &mut ProviderPin| p.oid += 1,
            |p: &mut ProviderPin| p.digest.push('0'),
            |p: &mut ProviderPin| p.method = "gist".into(),
            |p: &mut ProviderPin| p.planned = true,
        ] {
            let before = plan.wire_fingerprint();
            let mut changed = plan.clone();
            edit(&mut changed.provider_pins[0]);
            assert_ne!(changed.wire_fingerprint(), before);
        }
        // Negative: an unknown field, and an unknown kind, are refused.
        for bad in [
            json.replace("\"oid\":16500", "\"oid\":16500,\"invented\":true"),
            json.replace("\"kind\":\"class\"", "\"kind\":\"type\""),
        ] {
            assert!(serde_json::from_str::<SavedPlan>(&bad).is_err(), "{bad}");
        }
    }

    /// The drop evidence is new, so a plan without a drop writes none of it and
    /// keeps its bytes; one with a drop carries its pin, and an older reader
    /// refuses the field (the version moved with it, DEC-2447.8).
    #[test]
    fn a_plan_without_a_drop_writes_no_drop_evidence_and_one_with_a_drop_writes_it() {
        let plan = SavedPlan::new(
            PlanOrigin::Database,
            "minimal",
            "2026-11-02T00:00:00Z",
            PlanBaseline {
                description: "d".into(),
                checksum: "c".into(),
                database_collation: None,
                time_zone: None,
            },
            Default::default(),
            Default::default(),
        );
        let bare = serde_json::to_value(&plan).unwrap();
        assert!(bare.get("extension_drops").is_none(), "{bare}");
        assert!(bare.get("extension_changes").is_none(), "{bare}");
        assert!(bare.get("extension_pins").is_none());
        let mut dropping = plan.clone();
        let definition = crate::Extension {
            schema: "ext".into(),
            version: "1.0".into(),
        };
        dropping.extension_drops.push(ExtensionDropPin {
            uid: "e_aaaaaa".parse().unwrap(),
            name: "citext".into(),
            definition: definition.clone(),
            manifest: crate::ExtensionProvider {
                definition,
                requires: Default::default(),
                members: Default::default(),
            },
            outside: Default::default(),
            routines: Default::default(),
        });
        let written = serde_json::to_value(&dropping).unwrap();
        assert_eq!(written["extension_drops"][0]["name"], "citext");
        assert!(written["extension_drops"][0].get("outside").is_none());
        let back: SavedPlan = serde_json::from_value(written).unwrap();
        assert_eq!(back, dropping);
        // The evidence is part of what the plan is: it changes the checksum.
        assert_ne!(plan.wire_fingerprint(), dropping.wire_fingerprint());
        // Negative: a drop change with nothing to wait for writes neither list.
        let change = serde_json::to_value(crate::Change::Extension(
            crate::ExtensionChange::DropExtension {
                uid: "e_aaaaaa".parse().unwrap(),
                name: "citext".into(),
                definition: crate::Extension {
                    schema: "ext".into(),
                    version: "1.0".into(),
                },
                requirers: Default::default(),
                releases: Default::default(),
                index_releases: Default::default(),
                search_releases: Default::default(),
            },
        ))
        .unwrap();
        let payload = change.get("drop_extension").unwrap_or(&change);
        assert!(
            payload.get("requirers").is_none() && payload.get("releases").is_none(),
            "{change}"
        );
    }

    fn bare_plan() -> SavedPlan {
        SavedPlan::new(
            PlanOrigin::Database,
            "postgres",
            "2026-11-02T00:00:00Z",
            PlanBaseline {
                time_zone: None,
                description: "d".into(),
                checksum: "c".into(),
                database_collation: None,
            },
            ChangeSet::default(),
            IdsFile::default(),
        )
    }

    fn passed(path: &str, sha: char) -> crate::TargetAssertion {
        crate::TargetAssertion {
            path: path.into(),
            sha256: sha.to_string().repeat(64),
            outcome: crate::AssertionOutcome::Pass,
        }
    }

    /// DEC-2401.4: a plan with no assertion keeps its bytes (and the version),
    /// and a recorded one is sealed by the checksum, by content and by order.
    #[test]
    fn target_assertions_are_absent_when_empty_and_sealed_by_the_checksum() {
        let plain = bare_plan();
        assert!(
            !serde_json::to_string(&plain)
                .unwrap()
                .contains("target_assertions")
        );

        let mut one = plain.clone();
        one.target_assertions = vec![passed("a.sql", 'a')];
        assert_ne!(plain.wire_fingerprint(), one.wire_fingerprint());
        let back: SavedPlan = serde_json::from_str(&serde_json::to_string(&one).unwrap()).unwrap();
        assert_eq!(back, one);
        assert_eq!(back.wire_fingerprint(), one.wire_fingerprint());

        let mut edited = one.clone();
        edited.target_assertions[0].sha256 = "b".repeat(64);
        assert_ne!(one.wire_fingerprint(), edited.wire_fingerprint());

        let mut two = plain.clone();
        two.target_assertions = vec![passed("a.sql", 'a'), passed("b.sql", 'b')];
        let mut swapped = plain;
        swapped.target_assertions = vec![passed("b.sql", 'b'), passed("a.sql", 'a')];
        assert_ne!(two.wire_fingerprint(), swapped.wire_fingerprint());
    }

    #[test]
    fn a_record_naming_no_file_or_hash_is_refused_not_read_as_observed() {
        let mut plan = bare_plan();
        plan.target_assertions = vec![passed("a.sql", 'a')];
        assert!(plan.validate_analysis().is_ok());
        for broken in [
            crate::TargetAssertion {
                path: "".into(),
                ..passed("a.sql", 'a')
            },
            crate::TargetAssertion {
                sha256: "abc".into(),
                ..passed("a.sql", 'a')
            },
        ] {
            plan.target_assertions = vec![passed("ok.sql", 'a'), broken];
            assert!(plan.validate_analysis().is_err());
        }
    }

    /// The field is part of the format: an unknown outcome is not a pass.
    #[test]
    fn a_plan_file_with_a_non_pass_outcome_is_not_readable() {
        let mut plan = bare_plan();
        plan.target_assertions = vec![passed("a.sql", 'a')];
        let json = serde_json::to_string(&plan)
            .unwrap()
            .replace("\"pass\"", "\"violation\"");
        assert!(serde_json::from_str::<SavedPlan>(&json).is_err());
    }

    /// An update is sealed with a manifest before and after and the path, in the
    /// checksum, and a plan with none writes no such field, so older bytes are
    /// kept (DEC-2447.10).
    #[test]
    fn a_plan_with_an_update_writes_its_pin_and_one_without_does_not() {
        let plan = SavedPlan::new(
            PlanOrigin::Database,
            "minimal",
            "2026-11-03T00:00:00Z",
            PlanBaseline {
                description: "d".into(),
                checksum: "c".into(),
                database_collation: None,
                time_zone: None,
            },
            Default::default(),
            Default::default(),
        );
        assert!(
            serde_json::to_value(&plan)
                .unwrap()
                .get("extension_changes")
                .is_none()
        );
        let at = |version: &str| crate::Extension {
            schema: "ext".into(),
            version: version.into(),
        };
        let provider = |version: &str| crate::ExtensionProvider {
            definition: at(version),
            requires: Default::default(),
            members: Default::default(),
        };
        let mut updating = plan.clone();
        updating.extension_changes.push(ExtensionChangePin {
            uid: "e_aaaaaa".parse().unwrap(),
            name: "citext".into(),
            from: at("1.4"),
            to: at("1.6"),
            path: ["1.4", "1.5", "1.6"].map(str::to_owned).to_vec(),
            before: provider("1.4"),
            after: provider("1.6"),
            routines: Default::default(),
        });
        let written = serde_json::to_value(&updating).unwrap();
        assert_eq!(written["extension_changes"][0]["path"][2], "1.6");
        let back: SavedPlan = serde_json::from_value(written).unwrap();
        assert_eq!(back, updating);
        assert_ne!(plan.wire_fingerprint(), updating.wire_fingerprint());
        // A move alone is the same pin with no versions walked, and it keeps the
        // empty path in the bytes it writes (DEC-2447.11).
        let mut moving = plan.clone();
        moving.extension_changes.push(ExtensionChangePin {
            uid: "e_aaaaaa".parse().unwrap(),
            name: "citext".into(),
            from: at("1.6"),
            to: crate::Extension {
                schema: "app".into(),
                version: "1.6".into(),
            },
            path: Vec::new(),
            before: provider("1.6"),
            after: provider("1.6"),
            routines: Default::default(),
        });
        let written = serde_json::to_value(&moving).unwrap();
        assert_eq!(
            written["extension_changes"][0]["path"],
            serde_json::json!([])
        );
        assert_eq!(
            serde_json::from_value::<SavedPlan>(written).unwrap(),
            moving
        );
        // Each part of the pin is covered: changing one changes the checksum.
        for edit in [
            (|p: &mut ExtensionChangePin| p.path.pop())
                as fn(&mut ExtensionChangePin) -> Option<String>,
            |p| {
                p.after.requires.insert("cube".into());
                None
            },
            |p| {
                p.before.definition.version = "1.3".into();
                None
            },
        ] {
            let mut other = updating.clone();
            edit(&mut other.extension_changes[0]);
            assert_ne!(other.wire_fingerprint(), updating.wire_fingerprint());
        }
    }

    fn edges(rows: &[(&str, &str)]) -> ObjectEdges {
        ObjectEdges::from_deps(&crate::object_ref::ObjectDeps(
            rows.iter()
                .map(|(owner, target)| (owner.parse().unwrap(), [target.parse().unwrap()].into()))
                .collect(),
        ))
        .unwrap()
    }

    /// An empty list is not written, an absent field reads as no edges, and a
    /// non-empty list is written and read back equal, with an edge that is not
    /// module to module as well (DEC-2469.7).
    #[test]
    fn a_plan_omits_an_empty_object_deps_and_reads_the_rest_back_equal() {
        let mut plan = bare_plan();
        let none = serde_json::to_string(&plan).unwrap();
        assert!(!none.contains("object_deps"), "{none}");
        assert_eq!(serde_json::from_str::<SavedPlan>(&none).unwrap(), plan);
        for rows in [
            &[("module::app.v", "module::app.f(integer)")][..],
            &[
                ("module::app.v", "table::app.t"),
                ("table::app.t", "module::app.v"),
            ],
        ] {
            plan.object_deps = edges(rows);
            let json = serde_json::to_string(&plan).unwrap();
            assert!(json.contains(r#""object_deps":["#), "{json}");
            assert_eq!(serde_json::from_str::<SavedPlan>(&json).unwrap(), plan);
        }
    }

    /// Like the other collections of a plan, an explicit empty list is the same
    /// plan as an absent field, and has the same checksum once read.
    #[test]
    fn an_explicit_empty_object_deps_is_the_plan_without_the_field() {
        let plan = bare_plan();
        let json = serde_json::to_string(&plan).unwrap();
        let explicit = json.replacen('{', r#"{"object_deps":[],"#, 1);
        assert_ne!(explicit, json);
        let read = serde_json::from_str::<SavedPlan>(&explicit).unwrap();
        assert_eq!(read, plan);
        assert_eq!(read.wire_fingerprint(), plan.wire_fingerprint());
    }

    /// The checksum is over the serialized plan, so an edit to the edges is an
    /// edit to what the approver saw. Negative: the same edges in any input
    /// order are one plan.
    #[test]
    fn a_plan_with_edges_changes_its_checksum_whatever_their_input_order() {
        let bare = bare_plan();
        let mut with = bare_plan();
        with.object_deps = edges(&[("module::app.v", "module::app.base")]);
        assert_ne!(with.wire_fingerprint(), bare.wire_fingerprint());
        let (a, b) = (
            ("module::app.a", "module::app.x"),
            ("module::app.b", "module::app.x"),
        );
        let (mut one, mut two) = (bare_plan(), bare_plan());
        one.object_deps = edges(&[a, b]);
        two.object_deps = edges(&[b, a]);
        assert_eq!(one.wire_fingerprint(), two.wire_fingerprint());
    }

    /// A plan of this version names its edges only as `object_deps`: the old
    /// key is not translated (a plan is never migrated, it is replanned), and
    /// an unreadable, unsorted or repeated list is refused and names the pair.
    #[test]
    fn a_plan_of_the_current_version_refuses_module_deps_and_a_bad_list() {
        let json = serde_json::to_string(&bare_plan()).unwrap();
        let legacy = json.replacen('{', r#"{"module_deps":{},"#, 1);
        let why = serde_json::from_str::<SavedPlan>(&legacy)
            .unwrap_err()
            .to_string();
        assert!(why.contains("unknown field `module_deps`"), "{why}");
        // Negative: an unsorted list is refused here as in a state row.
        let (a, b) = (
            ("module::app.a", "module::app.x"),
            ("module::app.b", "module::app.x"),
        );
        let mut plan = bare_plan();
        plan.object_deps = edges(&[a, b]);
        let sorted = serde_json::to_value(&plan.object_deps).unwrap();
        let mut reversed = sorted.clone();
        reversed.as_array_mut().unwrap().reverse();
        let json = serde_json::to_string(&plan).unwrap();
        let swapped = json.replace(&sorted.to_string(), &reversed.to_string());
        assert_ne!(swapped, json);
        let why = serde_json::from_str::<SavedPlan>(&swapped)
            .unwrap_err()
            .to_string();
        assert!(why.contains("`object_deps` is not sorted"), "{why}");
        assert!(why.contains("module::app.b"), "{why}");
        // Negative: a repeated pair is refused and named.
        let one = serde_json::to_value(edges(&[a])).unwrap().to_string();
        let one = one.trim_start_matches('[').trim_end_matches(']');
        let twice = serde_json::to_string(&bare_plan()).unwrap().replacen(
            '{',
            &format!(r#"{{"object_deps":[{one},{one}],"#),
            1,
        );
        let why = serde_json::from_str::<SavedPlan>(&twice)
            .unwrap_err()
            .to_string();
        assert!(
            why.contains("lists module::app.a -> module::app.x twice"),
            "{why}"
        );
        // Negative: an unreadable reference is refused by position.
        let bad = serde_json::to_string(&bare_plan()).unwrap().replacen(
            '{',
            r#"{"object_deps":[{"owner":1,"target":2}],"#,
            1,
        );
        let why = serde_json::from_str::<SavedPlan>(&bad)
            .unwrap_err()
            .to_string();
        assert!(why.contains("`object_deps` edge 0"), "{why}");
    }
}
