//! Environment state snapshots — written to each environment's `__pbps_state`
//! (SPEC §8).
//!
//! Keeping state in the database itself rather than in a CI artifact is what
//! makes multi-environment support fall out naturally: dev, staging and prod each
//! remember their own state, and an environment several versions behind needs no
//! artifact passing and no environment-mapping strategy at all.

use crate::declared::Declared;
use crate::ids::IdsFile;
use crate::module::ModuleDeps;
use crate::object_ref::ObjectEdges;
use crate::schema::Schema;
use schemars::JsonSchema;

/// The current state-snapshot format version.
///
/// The number is a release label, and what tells two builds apart is the fingerprint
/// recorded beside it (DEC-2412.2, DEC-2412.3). The history below is kept as written and
/// takes no new line: history lives in DEC entries, and a change adds neither a line nor a
/// number here until a release has frozen one.
///
/// Bumped to 2 when `Schema` grew `modules`: what a state records is what a
/// drift check compares, so an older client would deserialize a new snapshot,
/// silently ignore the modules in it, introspect only tables, and report a
/// clean verification for an environment whose managed procedure has drifted.
///
/// Bumped to 3 when a staged checkpoint's `ids` became the mapping *at that
/// checkpoint* rather than the plan's. An older client resuming a version 3
/// checkpoint would scope the live side by the plan's names and the recorded
/// side by the checkpoint's — two different sets of objects — and refuse the
/// resume with a checksum mismatch it cannot explain.
///
/// Bumped to 4 when module dependency annotations and failed attempts joined
/// the snapshot. The annotations are needed to order a later connected drop;
/// failed attempts make the audit promise explicit without changing the schema
/// recorded as the current baseline.
///
/// Bumped to 5 when `Schema` grew `roles` (ADR-0005), for the reason 2 was:
/// an older client would drop the field, compare every table and no role, and
/// report no drift about grants it never looked at.
///
/// Bumped to 6 when a module's key became a [`crate::ModuleId`] (ADR-0009 §1).
/// This one is not an added field but a changed meaning: a version 5 snapshot
/// spells a trigger as `app.audit` with its table in a field beside it, and
/// this build reads `app.audit` as a *view or routine* named `audit` and has
/// nowhere to put the table. Read partially it would say the environment has
/// a module it does not have, and no trigger where there is one. Refused, and
/// re-recorded — the project is pre-release and a baseline is one command
/// (DECISIONS 145).
///
/// Bumped to 7 when the state gained [`Declared`]: what each managed object
/// was declared as when last written, beside what the engine read back
/// (ADR-0009 §2.2, ADR-0013 §3–§4). A version 6 state stays readable, with
/// the field empty — see `OLDEST_READABLE_VERSION`.
///
/// Bumped to 8 when a table gained [`crate::Clustered`], its layout
/// (#1178). A version 7 state stays readable, and `None` is what it says:
/// see `OLDEST_READABLE_VERSION`.
///
/// Bumped to 9 when a column gained its collation (#1175). Versions 6 to 8
/// stay readable, for the reason 8 kept them: see `OLDEST_READABLE_VERSION`.
///
/// Bumped to 10 when an index gained its method and each key its operator
/// class (DEC-1169.1). Versions 6 to 9 stay readable: see
/// `OLDEST_READABLE_VERSION`.
///
/// Bumped to 11 when an index key could be an expression and the declared
/// record gained its text (DEC-1169.2). Versions 6 to 10 stay readable: see
/// `OLDEST_READABLE_VERSION`.
///
/// Bumped to 12 when a column gained its generation expression and the
/// declared record its text (DEC-1168.1). Versions 6 to 11 stay readable:
/// see `OLDEST_READABLE_VERSION`.
///
/// Bumped to 13 when a table gained its SQL Server computed columns and the
/// declared record their expressions (DEC-1174.1). Versions 6 to 12 stay
/// readable.
///
/// Bumped to 14 when a table gained its PostgreSQL replica identity
/// (DEC-1444.1). Versions 6 to 13 stay readable.
///
/// Bumped to 15 when a table gained its PostgreSQL storage parameters
/// (DEC-1441.1). Versions 6 to 14 stay readable.
///
/// Bumped to 16 when an index, a key and a unique constraint gained their
/// PostgreSQL storage parameters (DEC-1442.1). Versions 6 to 15 stay
/// readable.
///
/// Bumped to 17 when a table gained its PostgreSQL persistence (DEC-1443.1).
/// Versions 6 to 16 stay readable.
///
/// Bumped to 18 when a table gained its SQL Server period and system
/// versioning (DEC-1176.1). Versions 6 to 17 stay readable.
///
/// Bumped to 19 when a column's type could be a PostgreSQL array, `T[]`
/// (DEC-1167.1). Versions 6 to 18 stay readable.
///
/// Bumped to 20 when a table could be a PostgreSQL range-partitioned parent
/// or one of its partitions (DEC-1170.2). Versions 6 to 19 stay readable.
///
/// Bumped to 21 when a partition could hold its own column defaults and NOT
/// NULLs (DEC-1578.1). Versions 6 to 20 stay readable.
///
/// Bumped to 22 when a foreign key's action could be `restrict`
/// (DEC-1633.1). Versions 6 to 21 stay readable.
///
/// Bumped to 23 when a parent's partitions could be external (DEC-1533.1).
/// Versions 6 to 22 stay readable.
///
/// Bumped to 24 when a numbering source could hold its sequence's bounds,
/// cycle and cache (DEC-1921.1). Versions 6 to 23 stay readable.
///
/// Bumped to 25 when a partitioned table could be LIST or HASH, and a
/// partition bounded by a list or a modulus and remainder (DEC-1632.1).
/// Versions 6 to 24 stay readable.
///
/// Bumped to 26 for row-security flags and policies (DEC-1172.2). Versions
/// 6 to 25 stay readable: earlier readers excluded every such table.
///
/// Bumped to 27 for the derived `serial-sequences` permission (DEC-1892.1),
/// which a recorded role can hold. Versions 6 to 26 stay readable: they hold
/// none, and a read that lacks it is the drift the next plan corrects.
///
/// Readers refuse a version they do not understand rather than reading it
/// partially.
///
/// Version 4 is still read, and 3 is not, and the line between them is the
/// project's own rule about absence (DECISIONS 160). Every field a later
/// version adds defaults to empty, but "empty" is only a safe reading where it
/// is a *true* one. An environment recorded before roles were managed **is**
/// one with no managed roles, so a version 4 snapshot read by this build says
/// exactly what that environment was — and refusing it would leave a deployed
/// environment with no way to be read at all, since re-recording one reads the
/// latest entry first (DECISIONS 138). A version 3 snapshot predates
/// `module_deps`, and "no dependencies" is not a true reading of it but a
/// missing one: a later revision that removes several dependent modules has
/// no declaration left carrying their `depends_on:` edges, so the drop order
/// comes from the snapshot — and defaulted to empty it falls back to name
/// order, which can drop a schema-bound dependency before its dependent.
/// Refused, with the remedy `check_version` already names: re-record it with
/// `pbps baseline --reason ...`.
/// 28 records authored policy predicates independently (DEC-1172.2).
/// Version 29 admits existing user-type references (DEC-1523.2).
/// Version 30 records declared enums and domains (DEC-1635.1).
/// Version 31 records opaque baseline-only catalog evidence (DEC-2179.1).
/// Version 32 records authored domain expressions beside catalog definitions (DEC-1635.4).
/// Version 33 records a module's `options`: a view's `WITH SCHEMABINDING` and its
/// indexes (DEC-2329.1, DEC-2329.3).
/// Version 34 adds self-reported data work; earlier snapshots truthfully have none
/// (DEC-2402.1). Older clients must refuse the new kind rather than treat its
/// reporting checkout as deployed schema evidence.
/// Version 35 keeps per-link rebuild conversion history (DEC-2298.13).
/// Version 36 records exact installed PostgreSQL extensions (DEC-2447.1).
/// Version 37 keeps the target assertions the applied plan recorded (DEC-2401.4).
/// Version 38 records the GiST index method and a column key's collation (DEC-2448.2);
/// every older snapshot truthfully holds neither.
/// Version 39 records exclusion constraints (DEC-2448.3); every older snapshot truthfully
/// holds none.
/// Version 40 records the BRIN index method (DEC-2449.1); every older snapshot
/// truthfully holds none.
/// Version 42 records text search configurations and dictionaries (#2728); every older
/// snapshot truthfully holds none. 41 belongs to another change.
/// Version 43 records an exclusion key's operator qualified by the schema of the package
/// that provides it (DEC-2447.14); an older build would refuse the snapshot, and every older
/// snapshot truthfully holds only operators of `pg_catalog`.
/// Version 46 records a SQL Server table's, key's and index's `filegroup` (DEC-2813.1); every
/// older snapshot truthfully holds none, and an older build would reject the field.
/// Version 47 records the annotations as `object_deps`, a flat list of reference
/// pairs, in place of the module-only `module_deps` (DEC-2469.7); an older snapshot
/// is converted on read, see [`OBJECT_DEPS_VERSION`]. 44 and 45 were reserved and never
/// used; 46 belongs to another change.
/// Version 49 records standalone sequences (DEC-2721.1); every older snapshot truthfully
/// holds none. 48 was reserved and never used.
/// Version 50 records the retirement of an exclusion constraint in the snapshot's identities
/// (DEC-2448.4); every older snapshot truthfully holds none, and an older build would reject
/// the section.
/// Version 51 records a key's `opclass_parameters` (DEC-2449.2); every older snapshot
/// truthfully holds none, and an older build would reject the field.
/// Version 52 records `format_fingerprint` next to the number (DEC-2412.2). It is the last
/// number moved by a change: from here the number moves once per release, and what tells
/// two builds apart is the fingerprint.
pub const CURRENT_VERSION: u32 = 52;

/// The first version that records `object_deps` and no longer `module_deps`.
///
/// A constant of its own, not `CURRENT_VERSION`: the cut is where this one
/// format changed, and a later bump by another change must not move it. A row
/// below it is read through [`ObjectEdges::from_legacy`]; a row at or above it
/// must carry `object_deps` and may not carry `module_deps`.
pub const OBJECT_DEPS_VERSION: u32 = 47;

/// The oldest snapshot version this build reads as its own.
///
/// 6, not 4: the module key's meaning changed under the same spelling, so
/// there is no reading of an older snapshot that is merely incomplete. And 6,
/// not 7: version 7 adds what was *declared* beside the read-back, and a
/// version 6 state recorded none of it — so "nothing declared here" is what
/// that state truly says, and the differ falls back to the read-back it always
/// compared (DECISIONS 207, the same rule that keeps 4 readable).
///
/// Still 6 at version 8, whose `clustered` a version 6 or 7 state lacks
/// (#1178), and by the same rule: absent means the default layout, a
/// clustered primary key or a heap without one, and that is true of every
/// table the old reader wrote a state for, with one exception that is not
/// silent. The old reader adopted no clustered index other than a key's, and
/// since #1186 no key laid out otherwise; a table it recorded from before
/// #1186 with a nonclustered key now reads back with a `clustered` line its
/// state lacks, and the drift check stops on that before anything is planned
/// against the wrong layout — which is a finding with a remedy (`baseline`),
/// not a wrong recording carried forward.
///
/// Still 6 at version 9, whose column `collation` an older state lacks
/// (#1175): absent is the database default, and every column an older
/// reader recorded was under it or reported as a limitation (DECISIONS 443),
/// which no recorder accepts on a managed table. A state from before that
/// report, with a collated column recorded plain, reads back as drift.
///
/// Still 6 at version 10, whose index `method` and key `opclass` an older
/// state lacks (DEC-1169.1): absent is the B-tree under default classes, which is
/// every index an older reader recorded. It reported every other one as a
/// limitation, and no recorder accepts one of those on a managed table.
///
/// Still 6 at version 11, whose expression keys and their declared texts an
/// older state lacks (DEC-1169.2): an older reader recorded every key as a
/// column, which each was, and reported an expression index as a limitation,
/// which no recorder accepts on a managed table.
///
/// Still 6 at version 12, whose generation expressions an older state lacks
/// (DEC-1168.1): an older reader reported every generated column as a
/// limitation, and no recorder accepts one on a managed table, so no
/// recorded column was generated.
///
/// Still 6 at version 13, whose computed columns an older state lacks
/// (DEC-1174.1): an older reader left every computed column out as a
/// limitation, so no recorded table had one.
///
/// Still 6 at version 14, whose replica identities an older state lacks
/// (DEC-1444.1): an older reader left every table whose identity was not the
/// default out as a limitation, so every recorded table had the default,
/// which is what an absent identity reads as.
///
/// Still 6 at version 15, whose storage parameters an older state lacks
/// (DEC-1441.2). Here absence is not always a true reading: an older reader
/// did not read `reloptions` at all, so a tuned table was recorded without
/// them. It is not silent: the live read now carries them, so the drift
/// check stops the next plan and `verify` names the table, as with the
/// clustered layout of DEC-1178.2. Re-recording is `baseline`.
///
/// Still 6 at version 16, whose index storage parameters an older state
/// lacks (DEC-1442.2), for the same reason and with the same remedy: an
/// older reader did not read an index's `reloptions` either.
///
/// Still 6 at version 17, whose table persistence an older state lacks
/// (DEC-1443.2): an older reader left every unlogged table out as a
/// limitation, so every recorded table was permanent, which is what an
/// absent `unlogged` reads as.
///
/// Still 6 at version 18, whose `system_time` an older state lacks
/// (DEC-1176.2): an older reader left every table with a period out as a
/// limitation, so every recorded table was ordinary, which is what an absent
/// `system_time` reads as.
///
/// Still 6 at version 19, whose array types an older state never holds
/// (DEC-1167.2): an older reader left a table with an array column out as a
/// limitation, so no recorded column is an array.
///
/// Still 6 at version 20 (DEC-1170.2): an older reader left a partitioned
/// table and every partition out as a limitation, so every recorded table is
/// neither, which is what absent fields read as.
pub const OLDEST_READABLE_VERSION: u32 = 6;

/// How this state came about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum StateKind {
    /// A plan was applied normally.
    Apply,
    /// Rebaseline: differences are not pursued; the database as it stands
    /// becomes the new starting point.
    Baseline,
    /// The whole schema was built from the declarations in one shot (DR, or a
    /// new environment).
    Bootstrap,
    /// A checkpoint inside a staged apply: one statement of a staged plan
    /// completed, and the rest have not run yet (ADR-0003 decision 2).
    ///
    /// It is a state like any other — the schema recorded is the database as it
    /// stands — but it is deliberately a *different* kind, because an
    /// environment sitting on one is mid-deployment: planning or applying
    /// anything else against it would build on a half-finished change.
    Staged,
    /// An apply or bootstrap attempt failed. The schema and ids in this entry
    /// remain the last known current state; `reason` records the failure.
    Failed,
    /// External work reported by a job; the managed state is copied unchanged.
    DataWork,
}

impl StateKind {
    pub const ALL: [Self; Self::DataWork.position() + 1] = [
        Self::Apply,
        Self::Baseline,
        Self::Bootstrap,
        Self::Staged,
        Self::Failed,
        Self::DataWork,
    ];

    // Keep ALL in this exhaustive order so a new kind requires a nearby edit.
    const fn position(self) -> usize {
        match self {
            Self::Apply => 0,
            Self::Baseline => 1,
            Self::Bootstrap => 2,
            Self::Staged => 3,
            Self::Failed => 4,
            Self::DataWork => 5,
        }
    }

    /// Decide provenance for every new kind at compile time (DEC-2402.1).
    pub const fn establishes_schema(self) -> bool {
        match self {
            Self::Apply | Self::Baseline | Self::Bootstrap | Self::Staged => true,
            Self::Failed | Self::DataWork => false,
        }
    }

    /// The value stored in the ledger's `kind` column, matching the serde
    /// representation so the column and `state_json` cannot disagree.
    pub const fn as_str(self) -> &'static str {
        match self {
            StateKind::Apply => "apply",
            StateKind::Baseline => "baseline",
            StateKind::Bootstrap => "bootstrap",
            StateKind::Staged => "staged",
            StateKind::Failed => "failed",
            StateKind::DataWork => "data_work",
        }
    }
}

impl std::fmt::Display for StateKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// One environment's complete, verified state at a point in time.
///
/// The whole schema is stored, not a delta or a checksum: that is what lets
/// drift detection compare in full, what makes the snapshot usable as a backup,
/// and what lets it answer "what did this table look like three months ago?".
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct StateSnapshot {
    pub version: u32,
    /// The format identity of the build that recorded this snapshot (DEC-2412.2): what
    /// tells two development builds with the same `version` apart. Absent in every
    /// snapshot before version 52. Set only by [`StateSnapshot::stamp`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub format_fingerprint: Option<String>,
    /// The dialect of the engine that recorded this snapshot, spelt as the
    /// saved plan spells it (`mssql`, `postgres`, …). Absent in snapshots
    /// written before this field existed; an absent value is accepted as before.
    /// Set by [`StateSnapshot::stamp`]. A reader refuses another engine's
    /// (DEC-3073.1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dialect: Option<String>,
    /// Absent in versions 6–30: no evidence, so the parent refusal remains.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub baseline_evidence: Option<crate::baseline_evidence::BaselineEvidence>,
    pub kind: StateKind,

    /// Self-reported external work, never a change to the managed state.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data_work: Option<crate::DataWorkRecord>,

    /// The target assertions the applied plan recorded at plan time. Copied,
    /// never re-run: nothing user-supplied runs at apply (DEC-2401.4).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub target_assertions: Vec<crate::TargetAssertion>,

    /// The schema that environment actually has.
    pub schema: Schema,

    /// The identity mapping as of this state.
    ///
    /// Without it, an environment several versions behind cannot match the
    /// current declarations by uid, and a rename degrades into "drop plus add" —
    /// which is data loss. State and identity have to be stored together.
    pub ids: IdsFile,

    /// Explicit ordering edges as of this state. They sit beside the schema
    /// because creation order is not database state and must not participate
    /// in drift comparison.
    ///
    /// Always written, an empty list included, and never defaulted on read: a
    /// row of this version without it lost the field, which is not the same
    /// fact as "no edges" (absent, empty and unreadable are three results). A
    /// row older than [`OBJECT_DEPS_VERSION`] is converted by
    /// [`StateSnapshot::read_json`] before it gets here.
    pub object_deps: ObjectEdges,

    /// The commit that produced this state. `None` for a baseline taken outside
    /// version control.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git_sha: Option<crate::Text>,

    /// Checksum of the plan that was applied, matching the saved-plan pinning
    /// mechanism (SPEC §7.3).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan_checksum: Option<String>,

    pub operator: String,

    /// Required for a baseline: "why were the differences skipped?" is precisely
    /// what an audit asks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<crate::Text>,

    /// Present only on a [`StateKind::Staged`] checkpoint: how far through the
    /// staged plan this environment is.
    ///
    /// Its absence is what "this environment is not mid-deployment" means, so
    /// it is never written on any other kind.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub staged: Option<StagedProgress>,

    /// What was declared when each managed object was last written through
    /// this tool — module text, the three verbatim expressions, and the
    /// bindings — beside the schema read back (ADR-0009 §2.2, ADR-0013 §3–§4).
    /// Empty for a baseline or a snapshot, which record the database as it
    /// stands and applied nothing; and empty in a version 6 state, which
    /// recorded none, so reading one as empty is a *true* reading (DECISIONS
    /// 207).
    #[serde(default, skip_serializing_if = "Declared::is_empty")]
    pub declared: Declared,
}

/// How far a staged apply has got (ADR-0003 decision 2).
///
/// A staged plan runs outside a transaction, because the whole reason it is
/// staged is that it contains something a transaction cannot hold. Nothing
/// rolls back, so the only honest way to make a mid-way failure visible rather
/// than mysterious is to record each completed statement as it completes —
/// which is also what lets `--resume` know where to start.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct StagedProgress {
    /// How many of the plan's statements have run. The resume point.
    pub completed: usize,

    /// How many there are in total, so a reader of the ledger can see "3 of 5"
    /// without holding the plan file.
    pub total: usize,

    /// The statement that has just completed, verbatim.
    ///
    /// Stored because the operator meeting a failed staged apply needs to know
    /// what did run, and the plan file may be on a machine they do not have.
    pub last_statement: String,
}

impl StagedProgress {
    pub fn is_finished(&self) -> bool {
        self.completed >= self.total
    }
}

impl StateSnapshot {
    pub fn new(
        kind: StateKind,
        dialect: impl Into<String>,
        schema: Schema,
        ids: IdsFile,
        operator: impl Into<String>,
    ) -> Self {
        let mut snapshot = Self {
            version: 0,
            format_fingerprint: None,
            dialect: None,
            baseline_evidence: None,
            kind,
            data_work: None,
            target_assertions: Vec::new(),
            schema,
            ids,
            object_deps: ObjectEdges::default(),
            git_sha: None,
            plan_checksum: None,
            operator: operator.into(),
            reason: None,
            staged: None,
            declared: Declared::default(),
        };
        snapshot.stamp(dialect);
        snapshot
    }

    /// Records this build's format number, fingerprint and engine dialect together.
    ///
    /// The one place any of them is written, so a row re-stamped by a later write
    /// cannot take the number and keep another build's fingerprint (DEC-2412.2) or
    /// drop the engine that recorded it.
    pub fn stamp(&mut self, dialect: impl Into<String>) {
        self.version = CURRENT_VERSION;
        self.format_fingerprint = Some(format_identity().to_owned());
        self.dialect = Some(dialect.into());
    }

    /// A snapshot as a build at `version` wrote it, for a test that compares it
    /// with bytes captured then. Such a build recorded no fingerprint or dialect.
    #[doc(hidden)]
    pub fn as_written_at(mut self, version: u32) -> Self {
        self.version = version;
        self.format_fingerprint = None;
        self.dialect = None;
        self
    }

    /// Copy the previous managed state rather than reconstructing it from the
    /// reporting checkout, which may be on another branch (DEC-2402.1).
    pub fn recording_data_work(
        &self,
        dialect: impl Into<String>,
        work: crate::DataWorkRecord,
        operator: String,
        reason: crate::Reason,
        git_sha: Option<crate::Text>,
    ) -> Result<Self, crate::DataWorkError> {
        self.check_version().map_err(crate::DataWorkError)?;
        if self.staged.is_some() {
            return Err(crate::DataWorkError(
                "finish the staged deployment or baseline before recording data work".into(),
            ));
        }
        let mut next = self.clone();
        next.stamp(dialect);
        next.kind = StateKind::DataWork;
        next.data_work = Some(work);
        // The copied row's assertions belong to the apply that wrote it, not
        // to this report (DEC-2401.4).
        next.target_assertions.clear();
        next.operator = operator;
        next.reason = Some(reason.to_string().into());
        next.git_sha = git_sha;
        next.plan_checksum = None;
        next.validate_data_work()?;
        Ok(next)
    }

    /// Enforce the new kind's invariants on both serialized input and writes.
    /// Historical reasons remain opaque; only the new kind requires one.
    pub fn validate_data_work(&self) -> Result<(), crate::DataWorkError> {
        use crate::DataWorkError;
        match (&self.kind, &self.data_work) {
            (StateKind::DataWork, Some(work)) => {
                if self.version < 34 || self.staged.is_some() || self.plan_checksum.is_some() {
                    return Err(DataWorkError("data work requires snapshot version 34 or later, no staged progress and no applied-plan checksum".into()));
                }
                crate::Reason::new(self.reason.as_ref().map_or("", crate::Text::raw))
                    .map_err(|e| DataWorkError(e.to_string()))?;
                work.validate()
            }
            (StateKind::DataWork, None) => {
                Err(DataWorkError("data-work entry has no work record".into()))
            }
            (_, Some(_)) => Err(DataWorkError(
                "only a data-work entry can carry a work record".into(),
            )),
            (_, None) => Ok(()),
        }
    }

    /// Whether the database still equals this snapshot. Anything else is drift.
    ///
    /// Compared as the record names it: an object of a kind held by name only that the
    /// record does not hold is not a difference, a recorded one that is gone or changed
    /// is (DEC-2855.1).
    ///
    /// Compared without comments, as `verify` does ([`Schema::clear_descriptions`], the
    /// one rule for which comments a drift comparison reads): a comment written outside
    /// the declarations is no difference here, so `snapshot` never refuses over what
    /// `verify` calls no drift (DEC-3280.1).
    pub fn matches(&self, actual: &Schema) -> bool {
        // The usual case is an unchanged database: it needs no copy.
        if self.schema.recorded_matches(actual) {
            return true;
        }
        let mut recorded = self.schema.clone();
        let mut live = actual.clone();
        recorded.clear_descriptions();
        live.clear_descriptions();
        recorded.recorded_matches(&live)
    }

    /// Refuses a snapshot this build cannot read faithfully.
    ///
    /// For a snapshot already in hand — one this build built, or one
    /// [`Self::from_json`] has already admitted. Reading one from bytes goes
    /// through `from_json`, which asks this before the shape is parsed at all;
    /// `check_version_number` carries the reason.
    pub fn check_version(&self) -> Result<(), String> {
        check_version_number(self.version)
    }

    /// Refuses a snapshot whose recorded `dialect` is present and differs from
    /// `expected`, naming both. An absent `dialect` (from before this field
    /// existed) is accepted as before.
    ///
    /// `subject` names what `expected` belongs to (`"project"` for a snapshot
    /// file, `"database"` for a ledger row).
    pub fn check_dialect(&self, expected: &str, subject: &str) -> Result<(), String> {
        if let Some(found) = self.dialect.as_deref()
            && found != expected
        {
            return Err(format!(
                "was recorded for {} and this {subject} is {expected}",
                crate::escape::Escaped(found),
            ));
        }
        Ok(())
    }

    /// Reads a snapshot from a database's own ledger, refusing a present
    /// `dialect` that names another engine as a malformed (corrupted) row.
    /// An absent `dialect` is accepted as before.
    pub fn read_json_for_dialect(json: &str, expected: &str) -> Result<Self, Unreadable> {
        let snapshot = Self::read_json(json)?;
        snapshot
            .check_dialect(expected, "database")
            .map_err(Unreadable::Malformed)?;
        Ok(snapshot)
    }

    /// Reads a snapshot from its JSON form, checking the version **before** the
    /// shape.
    ///
    /// This is the only way to read one, and the order is the whole point.
    /// `StateSnapshot` carries `deny_unknown_fields`, and the fields a version
    /// adds or drops are exactly what an older snapshot spells differently — a
    /// version 5 module still carries a trigger's `on`. Parsed first, such a
    /// snapshot is refused as "unknown field `on`": a field the user never
    /// wrote, naming an internal shape instead of the one fact that explains
    /// the refusal and the one command that fixes it. The version is what the
    /// envelope is for, so it is read on its own first and
    /// `check_version`'s remedy is what the reader sees.
    ///
    /// The strict parse still runs afterwards, and still refuses an unknown
    /// field: within a version this build *does* read, a field it does not know
    /// is a hand-edited or corrupt row, and "absent, empty and unreadable are
    /// three different things".
    pub fn from_json(json: &str) -> Result<Self, String> {
        Self::read_json(json).map_err(|e| e.to_string())
    }

    /// [`from_json`](Self::from_json) with its two failures kept apart.
    ///
    /// A reader whose answer is a *list* of states — `state list` — shows the
    /// row either way and has to say which happened, because the remedies are
    /// different and one of them does not exist: there is no build of pbps that
    /// reads a truncated row (DECISIONS 222). `from_json` is this with the two
    /// flattened into the one sentence a reader of a single state wants.
    pub fn read_json(json: &str) -> Result<Self, Unreadable> {
        /// The envelope: the version, and deliberately nothing else.
        ///
        /// Unknown fields are allowed here — they are the rest of the snapshot.
        /// Refusing them is the strict parse's job, and only once the version
        /// says this build is entitled to an opinion about the shape.
        #[derive(serde::Deserialize)]
        struct Envelope {
            version: u32,
            #[serde(default)]
            format_fingerprint: Option<String>,
        }

        let envelope: Envelope =
            serde_json::from_str(json).map_err(|e| Unreadable::Malformed(e.to_string()))?;
        check_version_number(envelope.version).map_err(Unreadable::UnsupportedVersion)?;
        // At this build's number only, and before the strict parse: another build's
        // row would otherwise be refused as an unknown field (DEC-2412.2).
        crate::format::STATE
            .check(envelope.version, envelope.format_fingerprint.as_deref())
            .map_err(|e| {
                Unreadable::UnsupportedVersion(format!("this state {e}. {}", e.remedy()))
            })?;
        let snapshot: Self = if envelope.version < OBJECT_DEPS_VERSION {
            Self::read_before_object_deps(json, envelope.version)?
        } else {
            serde_json::from_str(json).map_err(|e| Unreadable::Malformed(e.to_string()))?
        };
        snapshot
            .validate_data_work()
            .map_err(|e| Unreadable::Malformed(e.to_string()))?;
        Ok(snapshot)
    }
}

impl StateSnapshot {
    /// Reads a row written before `object_deps`, whose edges are `module_deps`.
    ///
    /// The conversion is explicit and total: every pair becomes a
    /// module-to-module edge with no schema lookup and no filtering, so an
    /// edge whose owner is gone from that row's schema still orders the drop of
    /// that module (DEC-2469.7). The two fields are never both accepted, and a
    /// row of this age that already has the new one was written by no build:
    /// it is refused rather than trusted. The legacy path goes away with
    /// `OLDEST_READABLE_VERSION` at the first release (#1159).
    fn read_before_object_deps(json: &str, version: u32) -> Result<Self, Unreadable> {
        let malformed = |why: String| Unreadable::Malformed(why);
        serde_json::from_str::<EachMemberOnce>(json).map_err(|e| malformed(e.to_string()))?;
        let mut row: serde_json::Value =
            serde_json::from_str(json).map_err(|e| malformed(e.to_string()))?;
        let fields = row
            .as_object_mut()
            .ok_or_else(|| malformed("a state is a JSON object".into()))?;
        let legacy = fields.shift_remove("module_deps");
        if fields.contains_key("object_deps") {
            return Err(malformed(if legacy.is_some() {
                format!(
                    "a version {version} state holds both `module_deps` and `object_deps`; \
                     they are two sources for one fact"
                )
            } else {
                format!(
                    "a version {version} state cannot hold `object_deps`, which first \
                     appeared in version {OBJECT_DEPS_VERSION}"
                )
            }));
        }
        let edges = match legacy {
            None => ObjectEdges::default(),
            Some(deps) => ObjectEdges::from_legacy(
                &serde_json::from_value::<ModuleDeps>(deps)
                    .map_err(|e| malformed(format!("`module_deps`: {e}")))?,
            ),
        };
        fields.insert(
            "object_deps".into(),
            serde_json::to_value(&edges).expect("edges serialize"),
        );
        serde_json::from_value(row).map_err(|e| malformed(e.to_string()))
    }
}

/// A JSON text in which no object names a member twice.
///
/// A row below the cut is rewritten through a generic JSON value, and a value
/// keeps the last of two members with one name. The typed readers refuse a
/// repeated field, but they would run only after the value had dropped it. So
/// the text is read once before that, into nothing.
///
/// This is one rule for the whole row and it knows no field. It therefore also
/// refuses a repeated key of a map, of which the typed readers keep the last.
/// No build writes one.
struct EachMemberOnce;

impl<'de> serde::Deserialize<'de> for EachMemberOnce {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        use serde::de::{Error, MapAccess, SeqAccess, Visitor};
        struct Walk;
        impl<'de> Visitor<'de> for Walk {
            type Value = EachMemberOnce;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a JSON value")
            }
            fn visit_bool<E: Error>(self, _: bool) -> Result<Self::Value, E> {
                Ok(EachMemberOnce)
            }
            fn visit_i64<E: Error>(self, _: i64) -> Result<Self::Value, E> {
                Ok(EachMemberOnce)
            }
            fn visit_u64<E: Error>(self, _: u64) -> Result<Self::Value, E> {
                Ok(EachMemberOnce)
            }
            fn visit_f64<E: Error>(self, _: f64) -> Result<Self::Value, E> {
                Ok(EachMemberOnce)
            }
            fn visit_str<E: Error>(self, _: &str) -> Result<Self::Value, E> {
                Ok(EachMemberOnce)
            }
            fn visit_unit<E: Error>(self) -> Result<Self::Value, E> {
                Ok(EachMemberOnce)
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                while seq.next_element::<EachMemberOnce>()?.is_some() {}
                Ok(EachMemberOnce)
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut seen = std::collections::BTreeSet::new();
                while let Some(name) = map.next_key::<String>()? {
                    map.next_value::<EachMemberOnce>()?;
                    if let Some(twice) = seen.replace(name) {
                        // serde's own wording for a repeated field of a struct.
                        return Err(A::Error::custom(format_args!("duplicate field `{twice}`")));
                    }
                }
                Ok(EachMemberOnce)
            }
        }
        d.deserialize_any(Walk)
    }
}

/// Why a recorded state could not be read.
///
/// Three failures with three different remedies, and a message that flattened
/// any two of them sent an operator to the wrong one. A state outside the
/// readable version range is read by changing the build; a state that does
/// not parse is damage, and there is no version of this tool that reads it
/// (DECISIONS 222). A state this reader was refused is neither: the build is
/// fine and the row is not damaged, and folding it into `Malformed` would
/// report "this build cannot parse the snapshot" about a snapshot it was
/// never allowed to look at — a false statement in the tool's own audit
/// output (DECISIONS 435).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unreadable {
    /// The state named a version outside
    /// `OLDEST_READABLE_VERSION..=CURRENT_VERSION`. The message is
    /// [`check_version_number`]'s, which names the direction and the remedy.
    UnsupportedVersion(String),

    /// The state did not parse: either the envelope this reader needs before it
    /// can ask about the version, or — within a version it does read — the
    /// strict parse that refuses an unknown field.
    Malformed(String),

    /// The engine refused to let this reader see the recorded state at all —
    /// a permission denied on the column or the row, not a parse failure and
    /// not a version this build does not understand. The message names what
    /// was refused, in the engine's own words (DECISIONS 435).
    Denied(String),
}

impl Unreadable {
    /// The failure's own words, whichever it is.
    pub fn detail(&self) -> &str {
        match self {
            Self::UnsupportedVersion(m) | Self::Malformed(m) | Self::Denied(m) => m,
        }
    }
}

impl std::fmt::Display for Unreadable {
    /// The one sentence [`StateSnapshot::from_json`] has always given, so that
    /// telling the two apart changed no message a reader of a single state
    /// sees — and `Denied`, added later, follows the same shape rather than a
    /// new one.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnsupportedVersion(m) => write!(f, "{m}"),
            Self::Malformed(m) => write!(f, "malformed: {m}"),
            Self::Denied(m) => write!(f, "denied: {m}"),
        }
    }
}

/// What a snapshot records as the build that wrote it (DEC-2412.2): the fingerprint
/// of its shape, generated once per process.
///
/// The one function every writer, reader and rule test calls. A snapshot stores no
/// checksum of its own contents (`plan_checksum` is the applied plan's, only compared
/// for equality), so unlike a plan's it folds nothing else in.
pub fn format_identity() -> &'static str {
    crate::fingerprint::state_snapshot()
}

/// Refuses a version this build cannot read faithfully.
///
/// Free-standing because the question has to be asked before there is a
/// snapshot to ask it of ([`StateSnapshot::from_json`]);
/// [`StateSnapshot::check_version`] is the same question about one already in
/// hand, and both give the same sentence.
///
/// Asked at every read, because serde would otherwise accept a newer file by
/// ignoring the fields it does not know — and the fields a state gains are the
/// objects a drift check compares. Silently reporting "no drift" about half a
/// schema is the one answer this tool must never give.
fn check_version_number(version: u32) -> Result<(), String> {
    if (OLDEST_READABLE_VERSION..=CURRENT_VERSION).contains(&version) {
        return Ok(());
    }
    Err(format!(
        "this is a version {version} state and this build of pbps reads version \
         {CURRENT_VERSION}. {}",
        if version < CURRENT_VERSION {
            "It was recorded by an older pbps; re-record it with `pbps baseline --reason ...`."
        } else {
            "It was recorded by a newer pbps; upgrade this one rather than reading it \
             partially."
        }
    ))
}

/// [`check_version_number`], wrapped as the [`Unreadable`] a caller with no
/// [`StateSnapshot`] in hand can return directly.
///
/// A ledger's projected columns (issue #103, DECISIONS 435) give a timeline
/// reader a version and three counts without ever building a snapshot or
/// parsing `state_json` — so without this, that path had no way to ask the
/// same question [`StateSnapshot::read_json`] already asks of the JSON
/// fallback, and a row a newer pbps wrote could reach a reader as ordinary
/// counts instead of [`Unreadable::UnsupportedVersion`] (a round-1 review
/// finding on #103's own PR). `pbps_db::ledger::TimelineState::from_projected`
/// is the one place that calls this, so a third path built later cannot skip
/// it either — the check is unavoidable rather than merely present twice.
pub fn check_readable_version(version: u32) -> Result<(), Unreadable> {
    check_version_number(version).map_err(Unreadable::UnsupportedVersion)
}

/// A snapshot as a build older than [`OBJECT_DEPS_VERSION`] wrote it: without
/// `object_deps`, which such a row may not hold. For tests that force an old
/// version on today's struct; the edges must be empty, or they would be lost.
#[cfg(test)]
pub(crate) fn historical_row(snapshot: &StateSnapshot) -> String {
    let mut row = serde_json::to_value(snapshot).unwrap();
    let edges = row.as_object_mut().unwrap().shift_remove("object_deps");
    assert_eq!(
        edges,
        Some(serde_json::json!([])),
        "an old row has no edges here"
    );
    row.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::IdsFile;
    use crate::name::TableName;
    use crate::schema::{Column, Table};
    use crate::types::ColumnType;
    use indexmap::IndexMap;

    /// Serde accepts a newer file by ignoring what it does not know, and the
    /// fields a state gains are the objects a drift check compares. "No drift"
    /// about half a schema is the one answer this tool must never give.
    #[test]
    fn a_state_from_another_format_version_is_refused() {
        let mut snap = StateSnapshot::new(
            StateKind::Baseline,
            "postgres",
            Schema::default(),
            IdsFile::default(),
            "leon",
        );
        assert!(snap.check_version().is_ok());

        // The version before roles is read as an environment with none: the
        // fields it lacks default to empty, that is a *true* reading of it,
        // and refusing it would leave a deployed environment unreadable, its
        // re-record included (DECISIONS 138). The version before that is
        // refused, because "no module dependencies" is a missing reading
        // rather than a true one (DECISIONS 160).
        snap.version = OLDEST_READABLE_VERSION;
        assert!(snap.check_version().is_ok());
        snap.version = OLDEST_READABLE_VERSION - 1;
        assert!(snap.check_version().unwrap_err().contains("older pbps"));
        snap.version = CURRENT_VERSION + 1;
        assert!(snap.check_version().unwrap_err().contains("newer pbps"));
    }

    /// What an entry from before roles actually holds, read by this build: the
    /// same state with no roles, not an error and not a partial read.
    ///
    /// Version 3 by its number, not by the constant. It is a fixed historical
    /// format, and what makes it unreadable is a specific thing it lacks:
    /// `module_deps`. A test written against `OLDEST_READABLE_VERSION` follows
    /// the constant wherever it goes and pins nothing — it passed unchanged
    /// with the boundary moved back to 3 (DECISIONS 160).
    #[test]
    fn a_snapshot_from_before_module_dependencies_is_refused() {
        let mut snap = StateSnapshot::new(
            StateKind::Apply,
            "postgres",
            Schema::default(),
            IdsFile::default(),
            "leon",
        );
        snap.version = 3;
        let e = snap.check_version().expect_err("version 3 is not readable");
        assert!(e.contains("older pbps"), "{e}");
        // And the remedy, because refusing without one strands the operator.
        assert!(e.contains("pbps baseline"), "{e}");
    }

    /// Version 5 is what the trunk wrote before this phase, so it is what a
    /// deployed environment is most likely to be sitting on — and it is
    /// refused, not read partially. A version 5 snapshot spells a trigger as
    /// `app.audit` with its table in a field beside it; this build reads that
    /// key as a view and has nowhere to put the table (ADR-0009 §1). "No
    /// modules of that shape" is not a true reading of such a snapshot, it is
    /// a missing one, so the remedy is to re-record (DECISIONS 145, 203).
    /// Version 6 is the exception the sibling test pins: it recorded nothing
    /// as declared, and reading it so is true (DECISIONS 207).
    #[test]
    fn a_snapshot_from_before_module_identity_is_refused_with_its_remedy() {
        for version in 1..OLDEST_READABLE_VERSION {
            let mut snap = StateSnapshot::new(
                StateKind::Apply,
                "postgres",
                Schema::default(),
                IdsFile::default(),
                "leon",
            );
            snap.version = version;
            let e = snap
                .check_version()
                .expect_err("every earlier version is refused");
            assert!(e.contains("older pbps"), "version {version}: {e}");
            assert!(e.contains("pbps baseline"), "version {version}: {e}");
        }
        // Nothing older than 6 is readable, which is what makes the loop above
        // the whole story rather than a sample of it; 6 is readable because
        // the field 7 added is one it truly lacks.
        assert_eq!(OLDEST_READABLE_VERSION, 6);
    }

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

    #[test]
    fn versions_6_through_30_read_without_catalog_evidence() {
        let snapshot = StateSnapshot::new(
            StateKind::Baseline,
            "postgres",
            Schema::default(),
            IdsFile::default(),
            "o",
        );
        let mut json = serde_json::to_value(snapshot).unwrap();
        json.as_object_mut().unwrap().shift_remove("object_deps");
        assert!(json.get("baseline_evidence").is_none());
        for version in 6..=30 {
            json["version"] = serde_json::json!(version);
            let recorded = StateSnapshot::from_json(&json.to_string()).unwrap();
            assert!(recorded.baseline_evidence.is_none(), "version {version}");
        }
    }

    #[test]
    fn identical_schema_is_not_drift() {
        let snap = StateSnapshot::new(
            StateKind::Apply,
            "mssql",
            schema_with("nvarchar(255)"),
            IdsFile::default(),
            "leon",
        );
        assert!(snap.matches(&schema_with("nvarchar(255)")));
    }

    /// `snapshot` refuses a database that differs from the record; a text search object
    /// the record never held is not a difference, one it holds that moved is (DEC-2855.1).
    #[test]
    fn a_snapshot_matches_unless_a_recorded_text_search_object_moved() {
        let object = |template: &str| {
            let mut s = schema_with("nvarchar(255)");
            s.search.insert(
                crate::SearchRef::new(crate::SearchKind::Dictionary, "app.d".parse().unwrap()),
                crate::SearchObject::Dictionary {
                    template: template.parse().unwrap(),
                    options: Default::default(),
                },
            );
            s
        };
        let snap = |schema| {
            StateSnapshot::new(
                StateKind::Apply,
                "postgres",
                schema,
                IdsFile::default(),
                "o",
            )
        };
        assert!(snap(schema_with("nvarchar(255)")).matches(&object("pg_catalog.simple")));
        assert!(snap(object("pg_catalog.simple")).matches(&object("pg_catalog.simple")));
        // Negative: gone and altered are drift.
        assert!(!snap(object("pg_catalog.simple")).matches(&schema_with("nvarchar(255)")));
        assert!(!snap(object("pg_catalog.simple")).matches(&object("pg_catalog.synonym")));
    }

    #[test]
    fn any_difference_is_drift() {
        let snap = StateSnapshot::new(
            StateKind::Apply,
            "mssql",
            schema_with("nvarchar(255)"),
            IdsFile::default(),
            "leon",
        );
        assert!(
            !snap.matches(&schema_with("nvarchar(100)")),
            "a type change is drift"
        );
        assert!(
            !snap.matches(&Schema::default()),
            "a vanished table is drift"
        );
    }

    /// An older snapshot holds no sequences, and a database that has one nobody declared or
    /// recorded is not drifted from it (DEC-2721.1): the guard that refuses to record over a
    /// different state compares the same managed projection `verify` does. A recorded
    /// sequence that changed, or went, is still a difference, and so is anything else.
    #[test]
    fn a_sequence_nobody_recorded_is_not_drift_and_a_recorded_one_that_changed_is() {
        let sequence = |start| crate::Sequence {
            ty: crate::ColumnType::simple("bigint"),
            start,
            increment: 1,
            options: Default::default(),
        };
        // A version 43 snapshot, as it is read: no `sequences` key at all.
        let recorded = StateSnapshot::new(
            StateKind::Apply,
            "postgres",
            schema_with("nvarchar(255)"),
            IdsFile::default(),
            "leon",
        );
        let mut value = serde_json::to_value(&recorded).unwrap();
        value["version"] = 43.into();
        // A row that old carries no `object_deps` either (DEC-2469.7).
        value.as_object_mut().unwrap().shift_remove("object_deps");
        assert!(value["schema"].get("sequences").is_none());
        let old = StateSnapshot::from_json(&value.to_string()).unwrap();
        let mut live = schema_with("nvarchar(255)");
        live.sequences
            .insert("app.made_later".parse().unwrap(), sequence(1));
        assert!(old.matches(&live), "an undeclared, unrecorded sequence");
        // Negative: other drift is still drift beside it.
        let mut moved = schema_with("nvarchar(100)");
        moved.sequences = live.sequences.clone();
        assert!(!old.matches(&moved));
        // A recorded sequence is compared: changed, and gone, are both differences.
        let mut holds = recorded.clone();
        holds
            .schema
            .sequences
            .insert("app.kept".parse().unwrap(), sequence(1));
        let mut same = schema_with("nvarchar(255)");
        same.sequences
            .insert("app.kept".parse().unwrap(), sequence(1));
        assert!(holds.matches(&same));
        same.sequences
            .insert("app.kept".parse().unwrap(), sequence(50));
        assert!(!holds.matches(&same), "a recorded sequence that changed");
        assert!(
            !holds.matches(&schema_with("nvarchar(255)")),
            "and one that went"
        );
    }

    /// Case differences must not count as drift, or every introspection could
    /// raise a false alarm.
    #[test]
    fn type_case_is_not_drift() {
        let snap = StateSnapshot::new(
            StateKind::Apply,
            "mssql",
            schema_with("NVARCHAR(255)"),
            IdsFile::default(),
            "leon",
        );
        assert!(snap.matches(&schema_with("nvarchar(255)")));
    }

    /// Asserted on the parsed document, not on a substring of it. A snapshot
    /// embeds an [`IdsFile`], which carries a `version` of its own, so
    /// `contains(r#""version":1"#)` went on passing after this format was
    /// bumped to 2, 3 and 4 — matching the nested field every time and
    /// checking nothing about the snapshot's own.
    #[test]
    fn version_is_recorded() {
        let snap = StateSnapshot::new(
            StateKind::Baseline,
            "postgres",
            Schema::default(),
            IdsFile::default(),
            "leon",
        );
        let json: serde_json::Value = serde_json::to_value(&snap).unwrap();
        assert_eq!(
            json["version"],
            serde_json::json!(CURRENT_VERSION),
            "{json}"
        );
        assert_eq!(json["kind"], serde_json::json!("baseline"), "{json}");
    }

    /// The ledger writes `kind` into a column of its own so `status` can filter
    /// without parsing JSON; the two spellings must be the same one.
    #[test]
    fn the_kind_column_matches_the_json_spelling() {
        for kind in StateKind::ALL {
            let json = serde_json::to_string(&kind).unwrap();
            assert_eq!(json, format!("\"{}\"", kind.as_str()));
        }
    }

    #[test]
    fn every_kind_has_its_exhaustive_position_in_all() {
        assert_eq!(StateKind::ALL.len(), 6); // One entry per position match arm.
        for (position, kind) in StateKind::ALL.into_iter().enumerate() {
            assert_eq!(kind.position(), position);
            assert_eq!(StateKind::ALL[kind.position()], kind);
        }
    }

    #[test]
    fn unknown_role_fields_in_the_ledger_are_malformed_state() {
        let mut schema = Schema::default();
        schema
            .roles
            .insert("app_reader".into(), crate::Role::default());
        let snapshot = StateSnapshot::new(
            StateKind::Apply,
            "postgres",
            schema,
            IdsFile::default(),
            "tester",
        );
        let mut json = serde_json::to_value(&snapshot).unwrap();
        assert_eq!(
            StateSnapshot::from_json(&json.to_string()).unwrap(),
            snapshot
        );
        json["schema"]["roles"]["app_reader"]["grnats"] = serde_json::json!({
            "dbo.customer": ["select"]
        });
        let error = StateSnapshot::read_json(&json.to_string()).unwrap_err();
        assert!(matches!(error, Unreadable::Malformed(_)), "{error}");
        assert!(
            error.to_string().contains("unknown field `grnats`"),
            "{error}"
        );
    }

    #[test]
    fn round_trips_through_json() {
        let mut snap = StateSnapshot::new(
            StateKind::Apply,
            "mssql",
            schema_with("bigint"),
            IdsFile::default(),
            "leon",
        );
        snap.git_sha = Some("bd4be74".into());
        snap.plan_checksum = Some("abc123".into());
        let back: StateSnapshot =
            serde_json::from_str(&serde_json::to_string(&snap).unwrap()).unwrap();
        assert_eq!(snap, back);
    }

    /// A staged checkpoint is what tells every other command that this
    /// environment is mid-deployment, so the marker has to survive the round
    /// trip through `state_json` intact.
    /// The declared record rides in the snapshot's JSON and comes back equal:
    /// module text, all three expressions and a binding. A snapshot that
    /// declares nothing writes no `declared` key at all, so a baseline's JSON
    /// is what it was.
    #[test]
    fn the_declared_record_round_trips_through_json_and_is_absent_when_empty() {
        let mut snap = StateSnapshot::new(
            StateKind::Apply,
            "postgres",
            Schema::default(),
            IdsFile::default(),
            "leon",
        );
        assert!(!serde_json::to_string(&snap).unwrap().contains("declared"));
        let t: TableName = "dbo.t".parse().unwrap();
        snap.declared
            .modules
            .insert("dbo.v".parse().unwrap(), "SELECT 1".to_owned());
        snap.declared
            .expressions
            .defaults
            .entry(t.clone())
            .or_default()
            .insert("n".into(), "GETDATE()".to_owned());
        snap.declared
            .expressions
            .checks
            .entry(t.clone())
            .or_default()
            .insert("ck".to_owned().into(), "n > 0".to_owned());
        snap.declared
            .expressions
            .filters
            .entry(t.clone())
            .or_default()
            .insert(
                "ix".to_owned().into(),
                "n > 0 AND label <> 'none'".to_owned(),
            );
        snap.declared.bindings.modules.insert(
            "dbo.v".parse().unwrap(),
            crate::declared::Binding {
                candidates: [(
                    "helper".to_owned(),
                    [
                        "app.helper(integer)".to_owned(),
                        "app.helper(text)".to_owned(),
                    ]
                    .into_iter()
                    .collect(),
                )]
                .into_iter()
                .collect(),
            },
        );
        let json = serde_json::to_string(&snap).unwrap();
        assert!(json.contains("\"declared\""), "{json}");
        let back: StateSnapshot = serde_json::from_str(&json).unwrap();
        assert_eq!(back, snap);
        assert_eq!(back.version, CURRENT_VERSION);
    }

    /// The one a deployed environment is most likely to hit, and the reason
    /// `from_json` reads the version first.
    ///
    /// A version 5 snapshot spells a trigger as the plain name `app.audit`
    /// with its table in an `on` field beside it (ADR-0009 §1). Both `Module`
    /// and `StateSnapshot` carry `deny_unknown_fields`, so parsing the whole
    /// value first refuses it as "unknown field `on`" — a field the operator
    /// never wrote, naming this build's shape instead of the one fact that
    /// explains the refusal. The version is the envelope's job, so it is read
    /// alone first and the operator gets `check_version`'s remedy.
    ///
    /// Both halves are asserted: that the message names the version and the
    /// command, *and* that it never names the field. Asserting only the first
    /// would pass on a message that carried both.
    #[test]
    fn a_snapshot_from_before_module_ids_is_refused_by_version_not_by_shape() {
        let v5 = r#"{"version":5,"kind":"apply","schema":{"tables":{},"modules":{"app.audit":{"kind":"trigger","definition":"CREATE TRIGGER app.audit ...","on":"dbo.t"}}},"ids":{"version":1,"tables":{},"columns":{}},"operator":"leon"}"#;

        // The shape really is the thing that would have been reported: the
        // strict parse this test exists to get out of the way does fail, and
        // fails naming the field. Without this the test could pass over a
        // fixture that simply parsed.
        let by_shape = serde_json::from_str::<StateSnapshot>(v5)
            .expect_err("a version 5 trigger does not fit this build's shape");
        assert!(by_shape.to_string().contains("on"), "{by_shape}");

        let e = StateSnapshot::from_json(v5).expect_err("version 5 is not readable");
        assert!(e.contains("version 5"), "{e}");
        assert!(e.contains("older pbps"), "{e}");
        assert!(e.contains("pbps baseline"), "{e}");
        assert!(
            !e.contains("unknown field"),
            "the refusal names this build's shape: {e}"
        );
    }

    /// The other half: within a version this build reads, the strict parse
    /// still refuses a field it does not know. Reading the version first buys
    /// a better message for an old snapshot, not a laxer reader for a current
    /// one — a hand-edited or corrupt row is still unreadable, and unreadable
    /// is not the same as empty.
    #[test]
    fn an_unknown_field_in_a_readable_version_is_still_refused() {
        let stamp = crate::format::STATE.stamp_members();
        let current = format!(
            r#"{{{stamp},"kind":"apply","schema":{{"tables":{{}}}},"ids":{{"version":1,"tables":{{}},"columns":{{}}}},"operator":"leon","invented":true}}"#
        );
        let e = StateSnapshot::from_json(&current).expect_err("an unknown field is refused");
        assert!(e.contains("malformed"), "{e}");
        assert!(e.contains("invented"), "{e}");
    }

    /// A snapshot whose version is readable comes back whole, and one that is
    /// not JSON at all is refused as malformed rather than by its version —
    /// the envelope read has its own failure and must not borrow the other's
    /// message.
    #[test]
    fn from_json_reads_a_current_snapshot_and_refuses_bytes_that_are_not_one() {
        let snap = StateSnapshot::new(
            StateKind::Apply,
            "postgres",
            Schema::default(),
            IdsFile::default(),
            "leon",
        );
        let json = serde_json::to_string(&snap).unwrap();
        assert_eq!(StateSnapshot::from_json(&json).unwrap(), snap);

        for not_a_snapshot in ["", "null", "{}", "{\"version\":\"seven\"}", "not json"] {
            let e = StateSnapshot::from_json(not_a_snapshot)
                .expect_err("`{not_a_snapshot}` is not a snapshot");
            assert!(e.contains("malformed"), "`{not_a_snapshot}`: {e}");
        }
    }

    /// A version 6 state recorded nothing as declared, so reading it with the
    /// record empty says exactly what that state says — the same rule that
    /// keeps version 4 readable (DECISIONS 160, 207). A newer or older-than-6
    /// state is still refused.
    #[test]
    fn a_version_6_state_reads_with_nothing_declared() {
        let json = r#"{"version":6,"kind":"apply","schema":{"tables":{"dbo.t":{"columns":{"n":{"type":"int","nullable":true,"default":"((0))"}}}}},"ids":{"version":1,"tables":{},"columns":{}},"operator":"leon"}"#;
        let snap = StateSnapshot::read_json(json).expect("a version 6 state parses");
        assert!(snap.check_version().is_ok());
        assert!(snap.declared.is_empty());
        assert_eq!(
            snap.schema.tables[&"dbo.t".parse::<TableName>().unwrap()].columns["n"].value_source,
            crate::ValueSource::Default("((0))".into())
        );
        // Nor any layout (#1178): a state from before `clustered` is the
        // default layout, at version 6 and at 7 alike (DEC-1178.2).
        assert_eq!(
            snap.schema.tables[&"dbo.t".parse::<TableName>().unwrap()].clustered,
            None
        );
        let seven =
            StateSnapshot::read_json(&json.replace("\"version\":6", "\"version\":7")).unwrap();
        assert!(seven.check_version().is_ok());
        // Parsed directly, past the version gate, to ask `check_version` about
        // a snapshot in hand; a row of the current shape names its edges.
        let newer: StateSnapshot = serde_json::from_str(&json.replace(
            "\"version\":6",
            &format!("\"version\":{},\"object_deps\":[]", CURRENT_VERSION + 1),
        ))
        .unwrap();
        assert!(newer.check_version().unwrap_err().contains("newer pbps"));
    }

    #[test]
    fn a_version_30_state_keeps_catalog_domain_text_without_a_declaration_record() {
        let name: crate::TypeRef = "app.choice".parse().unwrap();
        let schema = Schema {
            types: [(
                name,
                crate::ManagedType::Domain {
                    base: "text".parse().unwrap(),
                    not_null: false,
                    default: Some("'a'::text".into()),
                    checks: [(
                        "allowed".into(),
                        "(VALUE = ANY (ARRAY['a'::text, 'b'::text]))".into(),
                    )]
                    .into(),
                    collation: None,
                },
            )]
            .into(),
            ..Schema::default()
        };
        let mut snapshot = StateSnapshot::new(
            StateKind::Apply,
            "postgres",
            schema.clone(),
            IdsFile::default(),
            "tester",
        );
        snapshot = snapshot.as_written_at(30);
        // Version 30 can have table provenance, but cannot have domain provenance.
        snapshot
            .declared
            .expressions
            .defaults
            .insert("app.t".parse().unwrap(), [("v".into(), "0".into())].into());
        let mut json = serde_json::to_value(&snapshot).unwrap();
        json.as_object_mut().unwrap().shift_remove("object_deps");
        assert!(json["declared"].get("types").is_none());
        let read = StateSnapshot::read_json(&json.to_string()).unwrap();
        assert!(read.declared.types.is_empty());
        assert_eq!(read.declared.overlay(&read.schema), schema);
        assert_eq!(read, snapshot);

        snapshot.stamp("postgres");
        snapshot.declared = Declared::from_schema(&schema);
        let round_trip =
            StateSnapshot::read_json(&serde_json::to_string(&snapshot).unwrap()).unwrap();
        assert_eq!(round_trip, snapshot);
        assert!(!round_trip.declared.types.is_empty());
    }

    #[test]
    fn a_staged_checkpoint_carries_its_progress_through_json() {
        let mut snap = StateSnapshot::new(
            StateKind::Staged,
            "mssql",
            schema_with("bigint"),
            IdsFile::default(),
            "leon",
        );
        snap.plan_checksum = Some("abc123".into());
        snap.staged = Some(StagedProgress {
            completed: 1,
            total: 3,
            last_statement: "CREATE INDEX [ix] ON [dbo].[t] ([a] ASC);".into(),
        });
        let back: StateSnapshot =
            serde_json::from_str(&serde_json::to_string(&snap).unwrap()).unwrap();
        assert_eq!(back, snap);
        assert!(!back.staged.unwrap().is_finished());
    }

    /// Every other kind must serialize without the marker: its presence is the
    /// signal, and an empty one written on an ordinary apply would leave every
    /// later command believing a deployment is still in flight.
    #[test]
    fn an_ordinary_state_carries_no_staged_marker() {
        let snap = StateSnapshot::new(
            StateKind::Apply,
            "postgres",
            Schema::default(),
            IdsFile::default(),
            "leon",
        );
        let json = serde_json::to_string(&snap).unwrap();
        assert!(!json.contains("staged"), "{json}");
    }

    /// DEC-2401.4: the assertions an applied plan recorded ride in the ledger
    /// entry and are absent when none were asked for, so earlier entries read
    /// as having none.
    #[test]
    fn target_assertions_round_trip_and_are_absent_when_empty() {
        let mut snap = StateSnapshot::new(
            StateKind::Apply,
            "postgres",
            Schema::default(),
            IdsFile::default(),
            "leon",
        );
        assert!(
            !serde_json::to_string(&snap)
                .unwrap()
                .contains("target_assertions")
        );
        snap.target_assertions = vec![crate::TargetAssertion {
            path: "checks/a.sql".into(),
            sha256: "c".repeat(64),
            outcome: crate::AssertionOutcome::Pass,
        }];
        let json = serde_json::to_string(&snap).unwrap();
        assert_eq!(StateSnapshot::from_json(&json).unwrap(), snap);
        // An older build refuses the unknown field rather than dropping it.
        assert!(json.contains("target_assertions"));
    }

    /// A data-work row is copied from the newest state; the assertions that
    /// state recorded passed for another plan and are not this report's.
    #[test]
    fn data_work_does_not_inherit_the_copied_rows_target_assertions() {
        let mut before = StateSnapshot::new(
            StateKind::Apply,
            "postgres",
            Schema::default(),
            IdsFile::default(),
            "leon",
        );
        before.target_assertions = vec![crate::TargetAssertion {
            path: "checks/a.sql".into(),
            sha256: "c".repeat(64),
            outcome: crate::AssertionOutcome::Pass,
        }];
        let work = crate::DataWorkRecord {
            identity: crate::DataWorkIdentity::ExternalVersion {
                version: "v7".into(),
            },
            expand_checksum: "a".repeat(64),
            outcome: crate::DataWorkOutcome::Failed,
            notes: None,
        };
        let next = before
            .recording_data_work(
                "postgres",
                work,
                "reporter".into(),
                crate::Reason::new("backfill").unwrap(),
                None,
            )
            .unwrap();
        assert!(next.target_assertions.is_empty());
        assert_eq!(before.target_assertions.len(), 1);
    }

    /// A row as the build before `object_deps` wrote it: no new field, edges
    /// as `module_deps`.
    fn old_row(version: u32, module_deps: Option<serde_json::Value>) -> serde_json::Value {
        let mut row =
            serde_json::from_str::<serde_json::Value>(&historical_row(&StateSnapshot::new(
                StateKind::Apply,
                "postgres",
                Schema::default(),
                IdsFile::default(),
                "o",
            )))
            .unwrap();
        row["version"] = version.into();
        if let Some(deps) = module_deps {
            row["module_deps"] = deps;
        }
        row
    }

    fn module(name: &str) -> crate::object_ref::ObjectRef {
        crate::object_ref::ObjectRef::legacy(name).unwrap()
    }

    #[test]
    fn a_row_below_the_cut_converts_module_deps_to_object_deps() {
        // `app.gone` is in no schema of the row: the conversion does not look,
        // so a removed module's edge still orders its drop.
        let row = old_row(
            OBJECT_DEPS_VERSION - 1,
            Some(serde_json::json!({
                "app.gone": ["app.base", "app.other"],
                "app.v": ["app.base"],
            })),
        );
        let read = StateSnapshot::from_json(&row.to_string()).unwrap();
        assert_eq!(read.version, OBJECT_DEPS_VERSION - 1);
        let expected: ModuleDeps = [
            (
                "app.gone".parse().unwrap(),
                ["app.base".parse().unwrap(), "app.other".parse().unwrap()].into(),
            ),
            (
                "app.v".parse().unwrap(),
                ["app.base".parse().unwrap()].into(),
            ),
        ]
        .into();
        assert_eq!(read.object_deps, ObjectEdges::from_legacy(&expected));
        assert_eq!(read.object_deps.to_deps().modules(), expected);
        assert_eq!(read.object_deps.len(), 3);
        // Negative: the legacy key is gone after the read, not carried beside.
        assert!(
            !serde_json::to_string(&read)
                .unwrap()
                .contains("module_deps"),
            "the converted row is written as object_deps only"
        );
    }

    #[test]
    fn a_row_below_the_cut_with_neither_field_reads_as_no_edges() {
        let row = old_row(OBJECT_DEPS_VERSION - 1, None);
        let read = StateSnapshot::from_json(&row.to_string()).unwrap();
        assert!(read.object_deps.is_empty());
        // The oldest readable row is below the cut too.
        let oldest = old_row(OLDEST_READABLE_VERSION, None);
        assert!(StateSnapshot::from_json(&oldest.to_string()).is_ok());
    }

    #[test]
    fn a_row_below_the_cut_holding_object_deps_is_refused() {
        let edges = serde_json::json!([]);
        let mut only = old_row(OBJECT_DEPS_VERSION - 1, None);
        only["object_deps"] = edges.clone();
        let why = StateSnapshot::from_json(&only.to_string()).unwrap_err();
        assert!(
            why.contains("object_deps") && why.contains("cannot hold"),
            "{why}"
        );
        let mut both = old_row(OBJECT_DEPS_VERSION - 1, Some(serde_json::json!({})));
        both["object_deps"] = edges;
        let why = StateSnapshot::from_json(&both.to_string()).unwrap_err();
        assert!(why.contains("both"), "{why}");
        // Negative: an unreadable legacy map is named, not read as empty.
        let bad = old_row(
            OBJECT_DEPS_VERSION - 1,
            Some(serde_json::json!({"app.v": 3})),
        );
        let why = StateSnapshot::from_json(&bad.to_string()).unwrap_err();
        assert!(why.contains("module_deps"), "{why}");
    }

    /// A row below the cut goes through a JSON value, and a hand-edited field
    /// must still be refused by name there, as in the strict parse. A caller
    /// shows that name to the operator (`--base` refusals).
    #[test]
    fn a_row_below_the_cut_still_refuses_an_unknown_field_by_name() {
        let mut row = old_row(OBJECT_DEPS_VERSION - 1, None);
        row["surprise"] = 1.into();
        let why = StateSnapshot::from_json(&row.to_string()).unwrap_err();
        assert!(why.contains("unknown field `surprise`"), "{why}");
        // Negative: the same row without it reads.
        row.as_object_mut().unwrap().shift_remove("surprise");
        assert!(StateSnapshot::from_json(&row.to_string()).is_ok());
    }

    /// A JSON value keeps the last of two members with one name, so the row
    /// below the cut is checked as text before it becomes one. Every case here
    /// was read without complaint through the value alone.
    #[test]
    fn a_row_below_the_cut_still_refuses_a_repeated_member_by_name() {
        let once = old_row(
            OBJECT_DEPS_VERSION - 1,
            Some(serde_json::json!({"app.v": ["app.base"]})),
        )
        .to_string();
        let refused = |from: &str, to: &str, name: &str| {
            let twice = once.replacen(from, to, 1);
            assert_ne!(twice, once, "the row has `{from}` to repeat");
            let why = StateSnapshot::from_json(&twice).unwrap_err();
            assert!(why.contains(&format!("duplicate field `{name}`")), "{why}");
        };
        // A field of the row; the value would have kept the second operator.
        refused(
            r#""operator":"#,
            r#""operator":"x","operator":"#,
            "operator",
        );
        // The legacy field itself: two sources for the edges.
        refused(
            r#""module_deps":"#,
            r#""module_deps":{},"module_deps":"#,
            "module_deps",
        );
        // A field of a nested struct.
        refused(r#""tables":{}"#, r#""tables":{},"tables":{}"#, "tables");
        // A key of a map: stricter than the typed reader, which keeps the last.
        refused(r#""app.v":"#, r#""app.v":[],"app.v":"#, "app.v");
        // Negative: the same row with every member once reads, edges and all.
        let read = StateSnapshot::from_json(&once).unwrap();
        assert_eq!(read.object_deps.len(), 1);
    }

    #[test]
    fn a_current_row_must_carry_object_deps_and_may_not_carry_module_deps() {
        let mut row = old_row(OBJECT_DEPS_VERSION, None);
        let why = StateSnapshot::from_json(&row.to_string()).unwrap_err();
        assert!(why.contains("missing field `object_deps`"), "{why}");
        row["object_deps"] = serde_json::json!([]);
        assert!(StateSnapshot::from_json(&row.to_string()).is_ok());
        row["module_deps"] = serde_json::json!({});
        let why = StateSnapshot::from_json(&row.to_string()).unwrap_err();
        assert!(why.contains("module_deps"), "{why}");
    }

    #[test]
    fn the_cut_is_its_own_constant_and_not_the_current_version() {
        // A later bump moves CURRENT_VERSION; the cut stays where the format
        // changed, or rows between the two would be read the wrong way.
        assert_eq!(OBJECT_DEPS_VERSION, 47);
        const { assert!(OBJECT_DEPS_VERSION <= CURRENT_VERSION) };
        const { assert!(OLDEST_READABLE_VERSION < OBJECT_DEPS_VERSION) };
    }

    #[test]
    fn a_snapshot_always_writes_object_deps_and_reads_back_equal() {
        let mut snapshot = StateSnapshot::new(
            StateKind::Apply,
            "postgres",
            Schema::default(),
            IdsFile::default(),
            "o",
        );
        let none = serde_json::to_string(&snapshot).unwrap();
        assert!(none.contains(r#""object_deps":[]"#), "{none}");
        assert_eq!(StateSnapshot::from_json(&none).unwrap(), snapshot);
        snapshot.object_deps = ObjectEdges::from_deps(&crate::object_ref::ObjectDeps(vec![
            (module("app.v"), [module("app.base")].into()),
            (
                "table::app.t".parse().unwrap(),
                ["module::app.v".parse().unwrap()].into(),
            ),
        ]))
        .unwrap();
        let json = serde_json::to_string(&snapshot).unwrap();
        assert_eq!(StateSnapshot::from_json(&json).unwrap(), snapshot);
    }

    #[test]
    fn an_unsorted_duplicate_or_unreadable_edge_list_is_refused_by_name() {
        let edge = |owner: &str, target: &str| {
            serde_json::json!({
                "owner": {"root": {"module": owner}, "part": "whole"},
                "target": {"root": {"module": target}, "part": "whole"},
            })
        };
        let read = |edges: serde_json::Value| {
            let mut row = old_row(OBJECT_DEPS_VERSION, None);
            row["object_deps"] = edges;
            StateSnapshot::from_json(&row.to_string())
        };
        let (a, b) = (edge("app.a", "app.x"), edge("app.b", "app.x"));
        assert!(read(serde_json::json!([a, b])).is_ok());
        let why = read(serde_json::json!([b, a])).unwrap_err();
        assert!(
            why.contains("not sorted") && why.contains("module::app.b"),
            "{why}"
        );
        let why = read(serde_json::json!([a, a])).unwrap_err();
        assert!(
            why.contains("twice") && why.contains("module::app.a"),
            "{why}"
        );
        let why = read(serde_json::json!([a, {"owner": 1, "target": 2}])).unwrap_err();
        assert!(why.contains("edge 1"), "{why}");
        let mut extra = edge("app.a", "app.x");
        extra["note"] = "x".into();
        let why = read(serde_json::json!([extra])).unwrap_err();
        assert!(why.contains("edge 0") && why.contains("note"), "{why}");
        let why = read(serde_json::json!({"app.a": ["app.x"]})).unwrap_err();
        assert!(why.contains("malformed"), "{why}");
    }
    fn fresh() -> StateSnapshot {
        StateSnapshot::new(
            StateKind::Apply,
            "postgres",
            Schema::default(),
            IdsFile::default(),
            "leon",
        )
    }

    fn as_row(snapshot: &StateSnapshot) -> String {
        serde_json::to_string(snapshot).unwrap()
    }

    #[test]
    fn a_new_snapshot_records_this_builds_number_and_identity_together() {
        let snapshot = fresh();
        assert_eq!(snapshot.version, CURRENT_VERSION);
        assert_eq!(
            snapshot.format_fingerprint.as_deref(),
            Some(format_identity())
        );
        let text = as_row(&snapshot);
        assert!(
            text.starts_with(&format!(
                r#"{{"version":{CURRENT_VERSION},"format_fingerprint":""#
            )),
            "{text}"
        );
        assert_eq!(StateSnapshot::read_json(&text).unwrap(), snapshot);
    }

    /// The same number is three results: this build's fingerprint, another
    /// build's, and none (DEC-2412.2).
    #[test]
    fn a_row_at_this_number_from_another_build_is_refused_by_its_build() {
        let mut snapshot = fresh();
        snapshot.format_fingerprint = Some("ab".repeat(32));
        let Err(Unreadable::UnsupportedVersion(why)) = StateSnapshot::read_json(&as_row(&snapshot))
        else {
            panic!("a row from another build is unsupported, not malformed");
        };
        assert_eq!(
            why,
            format!(
                "this state was written by a different development build of pbps (state format \
                 {CURRENT_VERSION}, fingerprint abababababab; this build's fingerprint is {}). \
                 Re-record it with `pbps baseline --reason ...`; a state file is taken again from \
                 a database this build recorded.",
                &format_identity()[..12]
            )
        );
        snapshot.format_fingerprint = None;
        let why = StateSnapshot::from_json(&as_row(&snapshot)).unwrap_err();
        assert!(
            why.contains("no fingerprint recorded") && why.contains("pbps baseline"),
            "{why}"
        );
    }

    /// A row from another build usually also holds a field this build lacks.
    /// It is refused for its build, which is the cause, and not for the field.
    #[test]
    fn the_build_is_checked_before_the_strict_parse() {
        let mut row: serde_json::Value = serde_json::to_value(fresh()).unwrap();
        row["format_fingerprint"] = "0".repeat(64).into();
        row["a_field_of_another_build"] = true.into();
        let why = StateSnapshot::from_json(&row.to_string()).unwrap_err();
        assert!(why.contains("different development build"), "{why}");
        assert!(!why.contains("malformed"), "{why}");
        // Negative: the same row from this build is refused by the strict parse.
        row["format_fingerprint"] = format_identity().into();
        let why = StateSnapshot::from_json(&row.to_string()).unwrap_err();
        assert!(
            why.contains("malformed") && why.contains("a_field_of_another_build"),
            "{why}"
        );
    }

    /// Every row written before this number has no fingerprint and stays
    /// readable, so upgrading re-baselines nothing.
    #[test]
    fn an_older_row_without_a_fingerprint_is_read_as_before() {
        let older = fresh().as_written_at(CURRENT_VERSION - 1);
        assert_eq!(StateSnapshot::read_json(&as_row(&older)).unwrap(), older);
        assert!(!as_row(&older).contains("format_fingerprint"));
    }

    /// A newer number keeps today's sentence, whatever fingerprint it holds.
    #[test]
    fn a_newer_row_keeps_the_newer_pbps_sentence() {
        let mut newer = fresh();
        newer.version = CURRENT_VERSION + 1;
        newer.format_fingerprint = Some("0".repeat(64));
        let why = StateSnapshot::from_json(&as_row(&newer)).unwrap_err();
        assert!(why.contains("recorded by a newer pbps"), "{why}");
        assert!(!why.contains("development build"), "{why}");
    }

    /// The timeline's projected path has only the number, so it stays number-only
    /// (DEC-2412.2): a row from another build is still listed.
    #[test]
    fn the_projected_number_check_does_not_ask_for_a_fingerprint() {
        assert!(check_readable_version(CURRENT_VERSION).is_ok());
        assert!(check_readable_version(CURRENT_VERSION + 1).is_err());
    }

    #[test]
    fn recording_data_work_stamps_the_row_it_writes() {
        let old = fresh().as_written_at(30);
        assert_eq!(old.format_fingerprint, None);
        let work = crate::DataWorkRecord {
            identity: crate::DataWorkIdentity::ExternalVersion {
                version: "job-v7".into(),
            },
            expand_checksum: "a".repeat(64),
            outcome: crate::DataWorkOutcome::Completed,
            notes: None,
        };
        let next = old
            .recording_data_work(
                "postgres",
                work,
                "leon".into(),
                crate::Reason::new("backfill").unwrap(),
                None,
            )
            .unwrap();
        assert_eq!(next.version, CURRENT_VERSION);
        assert_eq!(next.format_fingerprint.as_deref(), Some(format_identity()));
        assert_eq!(next.dialect.as_deref(), Some("postgres"));
    }

    #[test]
    fn the_state_version_follows_the_increment_rule() {
        let released = crate::format::released().map(|r| &r.state);
        assert_eq!(
            crate::format::check_increment("state", CURRENT_VERSION, format_identity(), released),
            Ok(())
        );
    }

    #[test]
    fn a_snapshot_records_its_dialect_and_round_trips() {
        // `pbps-model` is dialect-agnostic and cannot depend on `pbps-config`;
        // these are representative wire spellings rather than an engine registry.
        for dialect in ["mssql", "postgres", "sqlite"] {
            let snapshot = StateSnapshot::new(
                StateKind::Apply,
                dialect,
                Schema::default(),
                IdsFile::default(),
                "leon",
            );
            assert_eq!(snapshot.dialect.as_deref(), Some(dialect));
            let json = as_row(&snapshot);
            let value: serde_json::Value = serde_json::from_str(&json).unwrap();
            assert_eq!(value["dialect"], serde_json::json!(dialect));
            let back = StateSnapshot::read_json_for_dialect(&json, dialect).unwrap();
            assert_eq!(back, snapshot);
            assert_eq!(back.dialect.as_deref(), Some(dialect));
        }
    }

    #[test]
    fn a_snapshot_without_dialect_reads_as_absent_and_passes_dialect_checks() {
        // Older-version snapshot written before `dialect` existed.
        let older = fresh().as_written_at(CURRENT_VERSION - 1);
        assert_eq!(older.dialect, None);
        let older_json = as_row(&older);
        assert!(!older_json.contains("\"dialect\""), "{older_json}");
        let back = StateSnapshot::read_json_for_dialect(&older_json, "mssql").unwrap();
        assert_eq!(back, older);
        assert_eq!(back.check_dialect("mssql", "project"), Ok(()));

        // Current-version snapshot with `dialect` absent (negative case).
        let mut current = serde_json::to_value(fresh()).unwrap();
        current.as_object_mut().unwrap().shift_remove("dialect");
        let parsed = StateSnapshot::read_json_for_dialect(&current.to_string(), "mssql").unwrap();
        assert_eq!(parsed.dialect, None);
        assert_eq!(parsed.check_dialect("mssql", "project"), Ok(()));
        assert!(!as_row(&parsed).contains("\"dialect\""));
    }

    #[test]
    fn a_snapshot_dialect_check_refuses_another_engine_and_escapes_hostile_text() {
        let snapshot = StateSnapshot::new(
            StateKind::Apply,
            "mssql",
            Schema::default(),
            IdsFile::default(),
            "leon",
        );
        assert_eq!(snapshot.check_dialect("mssql", "project"), Ok(()));
        let why = snapshot
            .check_dialect("postgres", "project")
            .expect_err("another engine must be refused");
        assert_eq!(why, "was recorded for mssql and this project is postgres");

        let Err(Unreadable::Malformed(why)) =
            StateSnapshot::read_json_for_dialect(&as_row(&snapshot), "postgres")
        else {
            panic!("a ledger row for another engine is malformed");
        };
        assert_eq!(why, "was recorded for mssql and this database is postgres");

        // Negative: hostile dialect text is escaped in the refusal.
        let hostile = StateSnapshot::new(
            StateKind::Apply,
            "mssql\n\u{1b}[31m",
            Schema::default(),
            IdsFile::default(),
            "leon",
        );
        let why = hostile
            .check_dialect("postgres", "project")
            .expect_err("hostile dialect must be refused");
        assert!(
            !why.contains('\n') && !why.contains('\u{1b}') && why.contains("postgres"),
            "{why:?}"
        );
    }

    /// `snapshot` compares as `verify` does (DEC-3280.1): a comment on a table, a column or
    /// an index that the record does not hold, or holds differently, is no difference.
    /// Negative: a column that changed still is, with or without a comment beside it.
    #[test]
    fn a_snapshot_matches_a_database_that_differs_only_in_comments() {
        let name = TableName::new("app", "t");
        let mut recorded = Schema::default();
        let mut table = Table::default();
        table
            .columns
            .insert("id".into(), Column::new("integer".parse().unwrap()));
        recorded.tables.insert(name.clone(), table);
        let snapshot = StateSnapshot::new(
            StateKind::Apply,
            "postgres",
            recorded.clone(),
            IdsFile::default(),
            "leon",
        );

        let mut live = recorded.clone();
        let held = live.tables.get_mut(&name).unwrap();
        held.description = Some("ops note".into());
        held.columns["id"].description = Some("also".into());
        held.part_descriptions
            .indexes
            .insert("t_idx".into(), "by hand".into());
        assert_ne!(recorded, live, "the comments are there to be ignored");
        assert!(snapshot.matches(&live));

        // The record's own comment, changed by hand, is no more a difference than a new one.
        let mut commented = recorded.clone();
        commented.tables.get_mut(&name).unwrap().description = Some("declared".into());
        let commented = StateSnapshot::new(
            StateKind::Apply,
            "postgres",
            commented,
            IdsFile::default(),
            "leon",
        );
        assert!(commented.matches(&live));

        live.tables.get_mut(&name).unwrap().columns["id"].ty = "bigint".parse().unwrap();
        assert!(!snapshot.matches(&live));
        assert!(!commented.matches(&live));
    }
}
